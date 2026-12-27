//! The icon by the clock. It runs for every user without administrator rights and only reads the
//! state.

use crate::{
    model::{State, StatusResult},
    report,
    runner::{Backend, Rewind},
    tray::{self, Answer, Input, Reminder, Warning},
};
use std::{cell::RefCell, env, error::Error, process::Command, sync::mpsc, thread, time::Duration};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT},
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_USER, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY,
                NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW,
                DefWindowProcW, DestroyIcon, DestroyMenu, DispatchMessageW, GetMessageW,
                GetSystemMetrics, HICON, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
                PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
                SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu,
                TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_DESTROY,
                WM_LBUTTONDBLCLK, WM_NULL, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const FROM_ICON: u32 = WM_APP + 1;
const CHECKED: u32 = WM_APP + 2;
const NOTICE: u32 = WM_APP + 3;
/// The `windows` crate does not have it.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const TIMER: usize = 1;

struct Tray {
    window: HWND,
    state: State,
    icon: HICON,
    checking: bool,
    last_good: tray::Good,
    menu_open: bool,
    reminder: Reminder,
    warning: Warning,
    /// Something that has to be done soon.
    hint: Option<String>,
    results: mpsc::Receiver<StatusResult>,
    sender: mpsc::Sender<StatusResult>,
    /// Sent by Windows when the taskbar starts again and has lost all icons.
    taskbar_created: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Never holds the borrow while Windows runs a menu, because messages arrive during that time.
fn with<R>(use_it: impl FnOnce(&mut Tray) -> R) -> Option<R> {
    TRAY.with(|tray| tray.try_borrow_mut().ok()?.as_mut().map(use_it))
}

/// Runs until the user signs out of Windows.
pub fn run() -> Result<(), Box<dyn Error>> {
    if !super::is_first(w!(r"Local\RewindTray")) {
        return Ok(());
    }
    const CLASS: PCWSTR = w!("RewindTray");
    // SAFETY: the class and its procedure live as long as the program.
    let (window, taskbar_created) = unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        // Not a message-only window, because those do not hear about a new taskbar.
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            w!("Rewind tray icon"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        (window, RegisterWindowMessageW(w!("TaskbarCreated")))
    };
    let (sender, results) = mpsc::channel();
    let tray = Tray {
        window,
        state: State::Checking,
        icon: HICON::default(),
        checking: false,
        last_good: tray::Good::default(),
        menu_open: false,
        reminder: Reminder::default(),
        warning: Warning::default(),
        hint: None,
        results,
        sender,
        taskbar_created,
    };
    TRAY.with(|place| *place.borrow_mut() = Some(tray));
    with(|tray| {
        tray.show(State::Checking);
        tray.check();
    });
    super::notice::watch(window, NOTICE);
    let mut message = MSG::default();
    // SAFETY: the usual message loop. -1 means an error and ends it.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

impl Tray {
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            ..Default::default()
        }
    }

    fn show(&mut self, state: State) {
        // SAFETY: no pointers.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let icon = super::make_icon(tray::icon(state), size);
        let old = std::mem::replace(&mut self.icon, icon.unwrap_or_default());
        self.state = state;
        self.update();
        if !old.is_invalid() {
            // SAFETY: made by us, and the taskbar has its own copy.
            let _ = unsafe { DestroyIcon(old) };
        }
    }

    /// Changes the icon, or adds it if there is none. Right after sign-in there may be no taskbar
    /// yet. Then the next check or the message from the new taskbar adds it.
    fn update(&self) {
        let mut data = self.data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = FROM_ICON;
        data.hIcon = self.icon;
        let tip = tray::tip_with(self.state, self.hint.as_deref());
        fill(&mut data.szTip, &tip);
        // SAFETY: `data` is complete and has its size in it.
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
                && Shell_NotifyIconW(NIM_ADD, &data).as_bool()
            {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
        }
    }

    fn remind(&self) {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER;
        data.hBalloonIcon = self.icon;
        fill(&mut data.szInfoTitle, tray::REMINDER_TITLE);
        fill(&mut data.szInfo, tray::REMINDER);
        // SAFETY: as in `update`.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn check(&mut self) {
        if std::mem::replace(&mut self.checking, true) {
            return;
        }
        self.wake_after(tray::OVERDUE);
        let sender = self.sender.clone();
        // Windows handles are not `Send`, but posting to a window is allowed from any thread.
        let window = self.window.0 as isize;
        thread::spawn(move || {
            let _ = sender.send(Rewind::next_to_this_program().status());
            // SAFETY: Windows checks the window. The message carries no pointer.
            let _ = unsafe { PostMessageW(Some(HWND(window as _)), CHECKED, WPARAM(0), LPARAM(0)) };
        });
    }

    fn take_results(&mut self) {
        while let Ok(status) = self.results.try_recv() {
            self.checking = false;
            let now = super::uptime();
            self.hint = status.as_ref().ok().and_then(|s| s.warning.clone());
            let state = tray::state(Some(&status), now, self.last_good);
            if status.is_ok() {
                self.last_good = tray::Good {
                    time: now,
                    saving: state == State::Saving,
                };
            }
            self.show(state);
            if self.reminder.is_due(self.state, now) {
                self.remind();
            }
            if self.warning.is_due(self.state) {
                open();
            }
            self.wake_after(self.state.recheck());
        }
    }

    fn wake_after(&self, time: Duration) {
        // SAFETY: a timer of our own window. The same number replaces the old one.
        unsafe { SetTimer(Some(self.window), TIMER, time.as_millis() as u32, None) };
    }

    fn timer(&mut self) {
        if !self.checking {
            return self.check();
        }
        // The answer is overdue. The state from before must not stay, above all not FROZEN.
        self.hint = None;
        self.show(tray::state(None, super::uptime(), self.last_good));
        self.wake_after(tray::OVERDUE);
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        FROM_ICON => {
            let at = (wparam.0 as i16, (wparam.0 >> 16) as i16);
            let input = match lparam.0 as u32 & 0xFFFF {
                NIN_SELECT => Input::LeftClick,
                WM_LBUTTONDBLCLK => Input::LeftDoubleClick,
                WM_CONTEXTMENU => Input::RightClick,
                NIN_KEYSELECT => Input::Keyboard,
                NIN_BALLOONUSERCLICK => Input::ReminderClick,
                _ => return LRESULT(0),
            };
            // SAFETY: no pointers. This is true for both Shift keys.
            let shift = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) } < 0;
            match tray::answer(input, shift) {
                Answer::Nothing => {}
                Answer::Menu => menu(window, at),
                Answer::Open => open(),
            }
        }
        NOTICE => super::notice::changed(),
        CHECKED => {
            with(Tray::take_results);
        }
        WM_TIMER => {
            with(Tray::timer);
            super::notice::watch(window, NOTICE);
        }
        WM_DESTROY => {
            with(|tray| {
                // SAFETY: as in `update`.
                let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &tray.data()) };
            });
            // SAFETY: no pointers.
            unsafe { PostQuitMessage(0) };
        }
        _ if with(|tray| tray.taskbar_created == message).unwrap_or_default() => {
            with(|tray| tray.update());
        }
        // SAFETY: passed on unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn menu(window: HWND, (x, y): (i16, i16)) {
    const OPEN: usize = 1;
    let state = with(|tray| {
        tray.check();
        // Enter arrives twice.
        (!std::mem::replace(&mut tray.menu_open, true)).then_some(tray.state)
    });
    let Some(Some(state)) = state else { return };
    // SAFETY: the menu is destroyed after use, and Windows copies the texts.
    let chosen = unsafe {
        CreatePopupMenu().map(|menu| {
            let title = HSTRING::from(tray::title(state));
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &title);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, OPEN, &HSTRING::from(tray::OPEN));
            // Without these two, a click somewhere else does not close the menu.
            let _ = SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY;
            let chosen = TrackPopupMenu(menu, flags, x.into(), y.into(), None, window, None);
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        })
    };
    with(|tray| tray.menu_open = false);
    if chosen.is_ok_and(|chosen| chosen == OPEN) {
        open();
    }
}

/// Opens the window in a program of its own. If one is already open, that program brings it to
/// the front.
fn open() {
    let started = env::current_exe().and_then(|exe| Command::new(exe).spawn());
    match started {
        // SAFETY: no pointers. Only the program that got the click may give this away.
        Ok(window) => _ = unsafe { AllowSetForegroundWindow(window.id()) },
        Err(error) => _ = thread::spawn(move || report(&error.to_string())),
    }
}

/// Copies a text into a fixed place, cut off if it is too long, always with a zero at the end.
fn fill(place: &mut [u16], text: &str) {
    let room = place.len() - 1;
    for (to, from) in place.iter_mut().zip(text.encode_utf16().take(room)) {
        *to = from;
    }
}
