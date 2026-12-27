//! What only Windows can do: administrator rights, restarting and the tray icon.

pub mod notice;
pub mod tray;

use crate::{
    ADD_FOLDER, icon, model,
    runner::{Backend, Rewind},
    window::Area,
};
use std::{
    env,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_CANCELLED, GetLastError,
            HANDLE, WAIT_OBJECT_0,
        },
        Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{
            SystemInformation::{GetSystemDirectoryW, GetTickCount64},
            Threading::{
                CreateMutexW, GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken,
                WaitForSingleObject,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL},
            Shell::{
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW, ShellExecuteW,
            },
            WindowsAndMessaging::{
                CreateIconFromResourceEx, FindWindowW, HICON, LR_DEFAULTCOLOR, SW_HIDE, SW_RESTORE,
                SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    platform::windows::MonitorHandleExtWindows,
    window::Window,
};

pub const WINDOW_CLASS: &str = "RewindWindow";

/// The part of the screen that the taskbar leaves free.
pub fn work_area(window: &Window) -> Option<Area> {
    let screen = HMONITOR(window.current_monitor()?.hmonitor() as _);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size in it.
    if !unsafe { GetMonitorInfoW(screen, &mut info) }.as_bool() {
        return None;
    }
    let area = info.rcWork;
    let size = PhysicalSize::new(
        u32::try_from(area.right - area.left).ok()?,
        u32::try_from(area.bottom - area.top).ok()?,
    );
    Some((PhysicalPosition::new(area.left, area.top), size))
}

/// Tells the new process that it was started with administrator rights, so that it never asks
/// for them again and again.
pub const ELEVATED: &str = "--elevated";

pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut length = 0;
    // SAFETY: `elevation` has the size that is given, and the token is closed once.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        );
        let _ = CloseHandle(token);
        read.is_ok() && elevation.TokenIsElevated != 0
    }
}

/// Whether the window needs more rights than it has. Asks `rewind.exe`, but not for longer than
/// the owner would wait for a window.
pub fn must_elevate() -> bool {
    const PATIENCE: Duration = Duration::from_secs(5);
    if is_elevated() {
        return false;
    }
    let (sender, answer) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(Rewind::next_to_this_program().status());
    });
    answer
        .recv_timeout(PATIENCE)
        .is_ok_and(|status| model::needs_administrator(&status))
}

/// Starts this program again with administrator rights. Windows asks the user first. `Ok(false)`
/// if they said no.
pub fn open_elevated_window(folder: Option<&str>) -> Result<bool, String> {
    const REFUSED: usize = 5;
    const LAST_ERROR: usize = 32;
    let exe = env::current_exe().map_err(|error| error.to_string())?;
    let mut args = ELEVATED.to_owned();
    if let Some(folder) = folder {
        // A name with a quotation mark cannot exist, and a last backslash would hide the end mark.
        let folder = folder.trim_end_matches('\\');
        if folder.contains('"') {
            return Err("This is not the name of a folder.".into());
        }
        args = format!("{args} {ADD_FOLDER} \"{folder}\"");
    }
    // SAFETY: all strings live until the call returns.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &HSTRING::from(exe.as_path()),
            &HSTRING::from(args),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    match result.0 as usize {
        REFUSED => Ok(false),
        code if code > LAST_ERROR => Ok(true),
        code => Err(format!("Windows could not start Rewind (error {code}).")),
    }
}

/// Runs a program without a window and with administrator rights, and waits for its end.
pub fn run_as_administrator(exe: &Path, args: &str) -> Result<bool, String> {
    let (exe, args) = (HSTRING::from(exe), HSTRING::from(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings live until the end, and the process is closed once.
    unsafe {
        if let Err(error) = ShellExecuteExW(&mut info) {
            let refused = error.code() == ERROR_CANCELLED.to_hresult();
            return if refused {
                Ok(false)
            } else {
                Err(error.to_string())
            };
        }
        let mut code = 0;
        let ended = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0;
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        match (ended && read.is_ok(), code) {
            (true, 0) => Ok(true),
            (true, code) => Err(format!("rewind.exe original: exit code {code}")),
            (false, _) => Err("rewind.exe original: no answer".into()),
        }
    }
}

/// Whether this is the first program with this name. The name is taken until the program ends.
fn is_first(name: PCWSTR) -> bool {
    // SAFETY: the handle is closed once, and left open on purpose if the name is ours.
    match unsafe { CreateMutexW(None, false, name) } {
        Ok(mutex) => unsafe {
            let is_first = GetLastError() != ERROR_ALREADY_EXISTS;
            if !is_first {
                let _ = CloseHandle(mutex);
            }
            is_first
        },
        // Taken by a program with administrator rights.
        Err(error) => error.code() != ERROR_ACCESS_DENIED.to_hresult(),
    }
}

/// Brings the window to the front if it is already open. With `replaces`, the window that started
/// this one is about to close, so it gets a moment for that.
pub fn is_already_open(replaces: bool) -> bool {
    const STEP: Duration = Duration::from_millis(100);
    for _ in 0..if replaces { 30 } else { 1 } {
        if is_first(w!(r"Local\RewindWindow")) {
            return false;
        }
        if replaces {
            thread::sleep(STEP);
        }
    }
    // SAFETY: plain calls with a window that may be gone, which Windows checks.
    unsafe {
        if let Ok(window) = FindWindowW(&HSTRING::from(WINDOW_CLASS), PCWSTR::null()) {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
    }
    true
}

pub fn pick_folder() -> Option<String> {
    let folder = rfd::FileDialog::new()
        .set_title("Choose a folder")
        .pick_folder()?;
    Some(folder.to_string_lossy().into_owned())
}

pub fn restart() -> Result<(), String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Asked from Windows, because a user could change the variables that name this folder.
    let mut buffer = [0; 260];
    // SAFETY: the length comes with the buffer.
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    let folder = buffer.get(..length).filter(|folder| !folder.is_empty());
    let folder = folder.ok_or("The Windows folder was not found.")?;
    let output = Command::new(PathBuf::from(String::from_utf16_lossy(folder)).join("shutdown.exe"))
        .args(["/r", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "shutdown.exe: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    ))
}

/// To be destroyed by the caller.
fn make_icon(kind: icon::Kind, size: i32) -> windows::core::Result<HICON> {
    let bitmap = icon::bitmap(kind, size as u32);
    // SAFETY: the bitmap is complete and Windows copies it.
    unsafe { CreateIconFromResourceEx(&bitmap, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }
}

pub fn uptime() -> Duration {
    // SAFETY: no arguments.
    Duration::from_millis(unsafe { GetTickCount64() })
}

pub fn caps_lock() -> bool {
    // SAFETY: no pointers.
    unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) & 1 != 0 }
}

/// Exists once this user has closed the note about the hidden tray icon. Windows remembers for
/// each user where the icon is.
pub fn note_file() -> Option<PathBuf> {
    Some(
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
            .join("Rewind")
            .join("tray-note-closed"),
    )
}
