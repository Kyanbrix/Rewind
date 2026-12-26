//! `rewind.log` in the Rewind folder, on the real disk so it survives a reset.

use rewind_core::store::Paths;
use std::fs::{self, OpenOptions};
use std::io::Write;
use windows::Win32::System::SystemInformation::GetLocalTime;

const LIMIT: u64 = 1 << 20;

/// A log that cannot be written must not stop the work.
pub fn write(paths: &Paths, message: &str) {
    let path = paths.root().join("rewind.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = fs::rename(&path, paths.root().join("rewind.old.log"));
    }
    let t = unsafe { GetLocalTime() };
    let time = format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(&path) {
        let _ = writeln!(file, "{time} {message}");
    }
}
