//! Long copying for drives, in a program of its own: the service stays small, and nobody waits
//! for it. A copy that was cut off by a restart goes on at the next start.

use super::lock::{Lock, Signal};
use super::platform::Win;
use super::{is_admin, log, places, registry};
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use rewind_core::types::{Place, Work};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentProcess, PROCESS_MODE_BACKGROUND_BEGIN, SetPriorityClass,
};

/// Never returns. For the service, which waits here without using the processor.
pub fn serve() -> ! {
    loop {
        if let Err(e) = start_if_needed() {
            let _ = registry::note_running("Work", &format!("{e:#}"));
        }
        if Signal::WORK.wait().is_err() {
            loop {
                std::thread::park();
            }
        }
    }
}

fn start_if_needed() -> Result<()> {
    let needed = {
        let _lock = Lock::take()?;
        engine::next_work(&Win::open()?)?.is_some()
    };
    if needed {
        let this = std::env::current_exe().context("Could not find this program")?;
        let done = Command::new(this)
            .arg("work")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("Could not start copying")?;
        if !done.success() {
            // Not at once again, or a crash would repeat all day.
            bail!("Copying stopped. It goes on after the next restart.");
        }
    }
    Ok(())
}

/// Does all work that is waiting.
pub fn run() -> Result<()> {
    if !is_admin() {
        bail!("Only the Rewind service starts this.");
    }
    // Customers may be playing: use the processor and the disks only when they are free.
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN) };
    loop {
        let Some((place, work, copying)) = next()? else {
            return Ok(());
        };
        let result = match work {
            Work::CopyIn => places::copy_in(&place),
            Work::CopyOut(disk) => places::copy_out(&place, disk),
            Work::DeleteOriginals => places::delete_originals(&place),
        };
        // First, because a command that cancels this holds the other lock and waits for this one.
        drop(copying);
        let _lock = Lock::take()?;
        let mut win = Win::open()?;
        let outcome = engine::work_finished(&mut win, place.id, result)?;
        log::write(&win.paths, &outcome.message);
    }
}

fn next() -> Result<Option<(Place, Work, Lock)>> {
    let _lock = Lock::take()?;
    let win = Win::open()?;
    let Some((place, work)) = engine::next_work(&win)? else {
        return Ok(None);
    };
    log::write(&win.paths, &format!("{}: {work:?} starts", place.target));
    Ok(Some((place, work, Lock::copy()?)))
}
