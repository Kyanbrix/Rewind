//! Shows the messages of the service above everything else, also above a game. The window never
//! takes the keyboard away. Drawn by Windows itself, so it needs no memory while it is closed.

use crate::{
    icon,
    notice::{self, Kind, Shown, Step},
};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};
use windows::{
    Win32::{
        Foundation::{
            COLORREF, CloseHandle, ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
        },
        Graphics::Gdi::{
            BeginPaint, BitBlt, CLEARTYPE_QUALITY, CreateCompatibleBitmap, CreateCompatibleDC,
            CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_NOPREFIX,
            DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EndPaint,
            FillRect, FrameRect, GetDC, GetMonitorInfoW, HDC, HFONT, InvalidateRect,
            MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, PAINTSTRUCT, PtInRect,
            ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
        System::{
            Diagnostics::Debug::MessageBeep,
            LibraryLoader::GetModuleHandleW,
            Registry::{
                HKEY, HKEY_LOCAL_MACHINE, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RRF_RT_REG_SZ,
                RegCloseKey, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
            },
            Threading::{CreateEventW, INFINITE, WaitForSingleObject},
        },
        UI::{
            Accessibility::NotifyWinEvent,
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                CHILDID_SELF, CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyIcon,
                DestroyWindow, DispatchMessageW, DrawIconEx, EVENT_SYSTEM_ALERT,
                GetForegroundWindow, GetMessageW, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
                MA_NOACTIVATE, MB_ICONWARNING, MSG, OBJID_WINDOW, PostMessageW, RegisterClassW,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer, SetWindowPos,
                SetWindowTextW, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE,
                WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_POPUP,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const KEY: PCWSTR = w!(r"SOFTWARE\Rewind\Running");
const VALUE: PCWSTR = w!("Notice");
const CLASS: PCWSTR = w!("RewindNotice");

const WHITE: COLORREF = rgb(0xFF, 0xFF, 0xFF);
const INK: COLORREF = rgb(0x16, 0x20, 0x2B);
const RED: COLORREF = rgb(0xB3, 0x20, 0x1F);

// At 100 %.
const WIDTH: i32 = 460;
const BAND: i32 = 60;
const ICON: i32 = 28;
const MARGIN: i32 = 20;
const BUTTON: (i32, i32) = (110, 38);
/// From the edges of the screen.
const GAP: i32 = 16;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from_le_bytes([r, g, b, 0]))
}

#[derive(Default)]
struct Place {
    window: HWND,
    shown: Shown,
    button: RECT,
}

thread_local! {
    static PLACE: RefCell<Place> = RefCell::default();
}

/// Never holds the borrow while Windows sends messages to the window.
fn with<R>(use_it: impl FnOnce(&mut Place) -> R) -> Option<R> {
    PLACE.with(|place| {
        place
            .try_borrow_mut()
            .ok()
            .map(|mut place| use_it(&mut place))
    })
}

static WATCHING: AtomicBool = AtomicBool::new(false);

/// Sends `message` to `window` now and after every change by the service. Does nothing if that
/// already happens. The service makes the key, so it may not be there yet: call this again later.
pub fn watch(window: HWND, message: u32) {
    let mut key = HKEY::default();
    // SAFETY: `key` is closed by the thread, or was not opened.
    let opened = !WATCHING.load(Ordering::Relaxed)
        && unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, KEY, None, KEY_NOTIFY, &mut key) }
            == ERROR_SUCCESS;
    if !opened {
        return;
    }
    WATCHING.store(true, Ordering::Relaxed);
    let (window, key) = (window.0 as isize, key.0 as isize);
    let watch = move || {
        let key = HKEY(key as _);
        // SAFETY: the key and the event live until the end of the thread. Windows checks the
        // window, and the message carries no pointer.
        unsafe {
            if let Ok(event) = CreateEventW(None, false, false, None) {
                let filter = REG_NOTIFY_CHANGE_LAST_SET;
                // Asks first and lets the value be read then, so that no change is missed. Fails
                // when the key is deleted.
                while RegNotifyChangeKeyValue(key, false, filter, Some(event), true)
                    == ERROR_SUCCESS
                {
                    let window = Some(HWND(window as _));
                    let _ = PostMessageW(window, message, WPARAM(0), LPARAM(0));
                    WaitForSingleObject(event, INFINITE);
                }
                let _ = CloseHandle(event);
            }
            let _ = RegCloseKey(key);
            WATCHING.store(false, Ordering::Relaxed);
            let _ = PostMessageW(Some(HWND(window as _)), message, WPARAM(0), LPARAM(0));
        }
    };
    if thread::Builder::new()
        .stack_size(64 << 10)
        .spawn(watch)
        .is_err()
    {
        WATCHING.store(false, Ordering::Relaxed);
    }
}

/// Reads what the service has written and shows it.
pub fn changed() {
    show(read().as_deref());
}

fn read() -> Option<String> {
    let mut text = [0u16; 2048];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: the size of the space is given, and Windows puts a zero at the end.
    let result = unsafe {
        let place = text.as_mut_ptr().cast();
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(place),
            Some(&mut bytes),
        )
    };
    let end = text.iter().position(|unit| *unit == 0)?;
    (result == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..end]))
}

fn show(value: Option<&str>) {
    if let Some(step) = with(|place| place.shown.read(value, super::uptime())) {
        follow(step);
    }
}

fn follow(step: Step) {
    let window = with(|place| place.window).unwrap_or_default();
    match step {
        Step::Nothing => {}
        Step::Open => open(window),
        Step::Count { sound } => {
            if sound {
                beep();
            }
            // SAFETY: Windows checks the window.
            let _ = unsafe { InvalidateRect(Some(window), None, false) };
        }
        Step::Close => {
            with(|place| place.window = HWND::default());
            // SAFETY: our own window, from this thread.
            let _ = unsafe { DestroyWindow(window) };
        }
    }
}

fn beep() {
    // SAFETY: no pointers. Plays the warning sound of Windows and does not wait for its end.
    let _ = unsafe { MessageBeep(MB_ICONWARNING) };
}

fn open(mut window: HWND) {
    if window.is_invalid() {
        let Ok(new) = create() else { return };
        window = new;
        with(|place| place.window = new);
    }
    lay_out(window);
    beep();
    let words = with(|place| {
        let notice = place.shown.notice.as_ref()?;
        Some(format!(
            "{}. {}",
            notice.title(super::uptime()),
            notice.text
        ))
    });
    let words = HSTRING::from(words.flatten().unwrap_or_default());
    // SAFETY: the text lives until the call returns, and the timer belongs to the window.
    unsafe {
        SetTimer(Some(window), 1, 500, None);
        // For screen readers, because the window never gets the keyboard.
        let _ = SetWindowTextW(window, &words);
        NotifyWinEvent(
            EVENT_SYSTEM_ALERT,
            window,
            OBJID_WINDOW.0,
            CHILDID_SELF as i32,
        );
    }
}

fn create() -> windows::core::Result<HWND> {
    let area = work_area();
    // SAFETY: the class and its procedure live as long as the program. A second registration
    // fails and changes nothing.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            CLASS,
            w!("Rewind"),
            WS_POPUP,
            // On its screen from the start, so that it has the right scale.
            area.left,
            area.top,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

/// Of the screen where the customer works.
fn work_area() -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size in it. Without a window in front, it is the main screen.
    unsafe {
        let screen = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(screen, &mut info);
    }
    info.rcWork
}

/// Pixels for a length at 100 %.
fn scale(window: HWND) -> impl Fn(i32) -> i32 {
    // SAFETY: no pointers. 0 for a window that is gone.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96) as i32;
    move |length| length * dpi / 96
}

/// Makes the window as high as its text needs, and puts it at the bottom right, away from the
/// places where games and programs have their buttons.
fn lay_out(window: HWND) {
    let px = scale(window);
    let Some(Some((text, closes))) = with(|place| {
        let notice = place.shown.notice.as_ref()?;
        Some((notice.text.clone(), notice.can_be_closed()))
    }) else {
        return;
    };
    let mut body = RECT {
        right: px(WIDTH - 2 * MARGIN),
        ..Default::default()
    };
    // SAFETY: everything that is made here is freed here.
    unsafe {
        let screen = GetDC(Some(window));
        write(
            screen,
            &text,
            &mut body,
            px(16),
            400,
            INK,
            DT_WORDBREAK.0 | DT_CALCRECT.0,
        );
        ReleaseDC(Some(window), screen);
    }
    let button = if closes { px(BUTTON.1 + 12) } else { 0 };
    let height = px(BAND + 2 * MARGIN) + body.bottom + button;
    let width = px(WIDTH);
    let bottom = height - px(MARGIN);
    with(|place| {
        place.button = RECT {
            left: width - px(MARGIN + BUTTON.0),
            top: bottom - px(BUTTON.1),
            right: width - px(MARGIN),
            bottom,
        };
    });
    let area = work_area();
    let (x, y) = (area.right - width - px(GAP), area.bottom - height - px(GAP));
    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
    // SAFETY: Windows checks the window.
    unsafe {
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), x, y, width, height, flags);
        let _ = InvalidateRect(Some(window), None, false);
    }
}

/// `format` are the flags of `DrawTextW`. With `DT_CALCRECT` it only measures.
///
/// # Safety
/// `to` must be valid.
unsafe fn write(
    to: HDC,
    text: &str,
    place: &mut RECT,
    size: i32,
    weight: i32,
    color: COLORREF,
    format: u32,
) {
    let mut text: Vec<u16> = text.encode_utf16().collect();
    let mut format = windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(format);
    format |= DT_NOPREFIX;
    // SAFETY: the font is taken out of `to` before it is deleted.
    unsafe {
        let font: HFONT = CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            Default::default(),
            Default::default(),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let old = SelectObject(to, font.into());
        SetBkMode(to, TRANSPARENT);
        SetTextColor(to, color);
        DrawTextW(to, &mut text, place, format);
        SelectObject(to, old);
        let _ = DeleteObject(font.into());
    }
}

/// # Safety
/// `to` must be valid.
unsafe fn fill(to: HDC, place: &RECT, color: COLORREF) {
    // SAFETY: the brush is deleted after use.
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(to, place, brush);
        let _ = DeleteObject(brush.into());
    }
}

fn paint(window: HWND) {
    let mut info = PAINTSTRUCT::default();
    let px = scale(window);
    let drawing = with(|place| {
        let notice = place.shown.notice.clone()?;
        Some((notice, place.button))
    });
    // SAFETY: painting ends with the same window and data. Everything that is made here is freed
    // here, after it was taken out of `to`.
    unsafe {
        let screen = BeginPaint(window, &mut info);
        if let Some(Some((notice, button))) = drawing {
            let mut all = RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(window, &mut all);
            // Drawn elsewhere first, so that the countdown does not flicker.
            let to = CreateCompatibleDC(Some(screen));
            let picture = CreateCompatibleBitmap(screen, all.right, all.bottom);
            let old = SelectObject(to, picture.into());

            let color = if notice.kind == Kind::Restart {
                RED
            } else {
                INK
            };
            fill(to, &all, WHITE);
            let band = RECT {
                bottom: px(BAND),
                ..all
            };
            fill(to, &band, color);
            let size = px(ICON);
            if let Ok(image) = super::make_icon(icon::Kind::Problem, size) {
                let top = (px(BAND) - size) / 2;
                let _ = DrawIconEx(to, px(MARGIN), top, image, size, size, 0, None, DI_NORMAL);
                let _ = DestroyIcon(image);
            }
            let mut title = RECT {
                left: px(MARGIN + ICON + 14),
                ..band
            };
            let one_line = DT_SINGLELINE.0 | DT_VCENTER.0;
            let words = notice.title(super::uptime());
            write(to, &words, &mut title, px(21), 700, WHITE, one_line);

            let mut body = RECT {
                left: px(MARGIN),
                top: px(BAND + MARGIN),
                right: all.right - px(MARGIN),
                bottom: all.bottom,
            };
            write(
                to,
                &notice.text,
                &mut body,
                px(16),
                400,
                INK,
                DT_WORDBREAK.0,
            );
            if notice.can_be_closed() {
                let mut button = button;
                let edge = CreateSolidBrush(INK);
                FrameRect(to, &button, edge);
                write(
                    to,
                    "Close",
                    &mut button,
                    px(16),
                    700,
                    INK,
                    one_line | DT_CENTER.0,
                );
                // Visible on a white page too.
                FrameRect(to, &all, edge);
                let _ = DeleteObject(edge.into());
            } else {
                let edge = CreateSolidBrush(RED);
                FrameRect(to, &all, edge);
                let _ = DeleteObject(edge.into());
            }

            let _ = BitBlt(screen, 0, 0, all.right, all.bottom, Some(to), 0, 0, SRCCOPY);
            SelectObject(to, old);
            let _ = DeleteObject(picture.into());
            let _ = DeleteDC(to);
        }
        let _ = EndPaint(window, &info);
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => paint(window),
        // `paint` fills everything.
        WM_ERASEBKGND => return LRESULT(1),
        // A click must not take the keyboard from a game either.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            let at = POINT {
                x: i32::from(lparam.0 as i16),
                y: i32::from((lparam.0 >> 16) as i16),
            };
            let closes = with(|place| {
                let notice = place.shown.notice.as_ref()?;
                // SAFETY: no pointers that are kept.
                let hit = unsafe { PtInRect(&place.button, at) }.as_bool();
                (hit && notice.can_be_closed()).then(|| place.shown.close())
            });
            if let Some(Some(step)) = closes {
                follow(step);
            }
        }
        WM_TIMER => {
            // Some games put themselves on top again and again.
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            // SAFETY: Windows checks the window.
            let _ = unsafe { SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
            if let Some(step) = with(|place| place.shown.tick(super::uptime())) {
                follow(step);
            }
        }
        // A game can change the size of the screen.
        WM_DISPLAYCHANGE => lay_out(window),
        // SAFETY: passed on unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Shows a made-up message until it is closed.
pub fn demo(kind: &str) -> Result<(), String> {
    let value = notice::demo(kind, super::uptime()).ok_or("Use staff, restart or thawed.")?;
    show(Some(&value));
    let mut message = MSG::default();
    // SAFETY: the usual message loop. -1 means an error and ends it.
    unsafe {
        while with(|place| !place.window.is_invalid()) == Some(true)
            && GetMessageW(&mut message, None, 0, 0).0 > 0
        {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
