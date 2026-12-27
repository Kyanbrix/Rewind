//! `rewind.log` in the Rewind folder, on the real disk so it survives a reset.

use rewind_core::store::Paths;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::panic;
use std::sync::OnceLock;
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
        // Without the flush, the last lines are zeros after a power cut.
        let _ = writeln!(file, "{time} {message}").and_then(|()| file.sync_all());
    }
}

static STARTED: OnceLock<Paths> = OnceLock::new();

/// From now on, a panic in any thread is written here too, and so is every `note`.
pub fn start(paths: &Paths) {
    if STARTED.set(Paths::new(paths.root())).is_err() {
        return;
    }
    let print = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        note(&format!("Stopped by a bug: {panic}"));
        print(panic);
    }));
}

/// For code that does not know where Rewind is.
pub fn note(message: &str) {
    if let Some(paths) = STARTED.get() {
        write(paths, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A start writes a few lines, and each one waits for the disk.
    #[test]
    fn a_line_takes_no_noticeable_time() {
        let folder = std::env::temp_dir().join(format!("rewind-log-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (paths, start) = (Paths::new(&folder), Instant::now());
        for n in 0..20 {
            write(&paths, &format!("Line {n}"));
        }
        let each = start.elapsed() / 20;
        println!("{:.1} ms for a line", each.as_secs_f32() * 1000.0);
        let text = fs::read_to_string(folder.join("rewind.log")).unwrap();
        assert_eq!(text.lines().count(), 20);
        assert!(each < Duration::from_millis(300), "{each:?}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
