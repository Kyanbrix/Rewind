//! Looks at the free space of the real disk while Windows runs, for the service.

use super::{disk, files, load_config, log, native, now, page_file, registry, tree};
use crate::names;
use crate::watch::{self, Facts, RESERVE, Step, Watch};
use anyhow::{Context, Result, ensure};
use rewind_core::store::Paths;
use rewind_core::types::Booted;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use windows::Win32::Storage::FileSystem::{FILE_STANDARD_INFO, FileStandardInfo};
use windows::Win32::System::SystemInformation::GetTickCount64;

/// A new session is not empty. Too little given back is the safe side.
const NEW_SESSION: u64 = 1 << 30;

/// Does nothing unless the disk that Windows runs from grows with what is written. Otherwise it has
/// its full size from the start, and a restart gives nothing back.
pub fn start() -> Result<()> {
    if !registry::disks_grow("SYSTEM") && registry::running(registry::LAYER_GROWS).is_none() {
        return Ok(());
    }
    let watcher = Watcher::new()?;
    thread::Builder::new()
        .stack_size(128 << 10)
        .spawn(move || watcher.run())
        .context("Could not watch the free space")?;
    Ok(())
}

pub fn reserve(paths: &Paths) -> PathBuf {
    paths.root().join("reserve")
}

struct Watcher {
    paths: Paths,
    booted: Booted,
    keep_outside: Vec<String>,
}

impl Watcher {
    fn new() -> Result<Watcher> {
        // The real disk has no letter while customers use the PC.
        let root = registry::running("Folder").context("The service has not finished")?;
        let from = registry::running("BootedFrom").unwrap_or_default();
        let paths = Paths::new(root);
        Ok(Watcher {
            booted: names::booted_from(&from).context("The service has not finished")?,
            keep_outside: load_config(paths.root())?.keep_outside,
            paths,
        })
    }

    fn run(self) {
        let mut watch = Watch::default();
        loop {
            let pause = match self.facts() {
                Ok(facts) => {
                    let now = Duration::from_millis(unsafe { GetTickCount64() });
                    for step in watch.next(now, facts) {
                        self.log(&format!(
                            "{} GB are free besides the page file: {step:?}",
                            facts.free >> 30
                        ));
                        if let Err(e) = self.act(&step) {
                            self.log(&format!("{step:?} failed: {e:#}"));
                        }
                    }
                    watch.pause(facts.free)
                }
                Err(e) => {
                    self.log(&format!("{e:#}"));
                    Duration::from_secs(60)
                }
            };
            thread::sleep(pause);
        }
    }

    fn log(&self, message: &str) {
        log::write(&self.paths, message);
    }

    fn reserve(&self) -> PathBuf {
        reserve(&self.paths)
    }

    /// Holds a time. On the real disk, or the next session would not know it.
    fn restarted(&self) -> PathBuf {
        self.paths.root().join("restarted")
    }

    fn free(&self) -> Result<u64> {
        Ok(disk::space(self.paths.root())?.0)
    }

    fn facts(&self) -> Result<Facts> {
        let back = match self.booted {
            Booted::Session(session) => fs::metadata(self.paths.session(session))
                .context("Could not read the size of this session")?
                .len()
                .saturating_sub(NEW_SESSION),
            _ => 0,
        };
        let then: Option<u64> = fs::read_to_string(self.restarted())
            .ok()
            .and_then(|text| text.trim().parse().ok());
        let now = now()?;
        // `status` reports an error. The free space matters more here.
        let page_file = page_file::can_grow(self.paths.root(), self.booted).unwrap_or(0);
        Ok(Facts {
            free: self.free()?.saturating_sub(page_file),
            back,
            reserved: fs::metadata(self.reserve()).is_ok_and(|m| m.len() == RESERVE),
            thawed: matches!(self.booted, Booted::Layer(_)),
            // Either way round, because the clock can have been wrong.
            last_restart: then.map(|then| Duration::from_secs(now.abs_diff(then))),
        })
    }

    fn act(&self, step: &Step) -> Result<()> {
        let outside = &self.keep_outside;
        match step {
            Step::Reserve => {
                files::delete(&self.reserve())?;
                allocate(&self.reserve())
            }
            Step::Release => files::delete(&self.reserve()),
            Step::TellStaff => notice("staff", Duration::ZERO, &watch::staff_text(outside)),
            Step::Announce(time) => notice("restart", *time, &watch::restart_text(outside)),
            Step::Restart => {
                // The full disk can prevent this, and must not prevent the restart.
                if let Err(e) = self.note_restart() {
                    self.log(&format!("Could not note this restart: {e:#}"));
                }
                native("shutdown.exe", &["/r", "/f", "/t", "0"]).map(drop)
            }
            Step::WarnOwner => {
                registry::note_running(registry::DISK_FULL, "yes")?;
                notice("thawed", Duration::ZERO, &watch::owner_text(self.free()?))
            }
            Step::Stuck => registry::note_running(registry::DISK_FULL, "yes"),
            Step::Fine => {
                registry::note_running(registry::DISK_FULL, "")?;
                registry::note_running(NOTICE, "")
            }
        }
    }

    fn note_restart(&self) -> Result<()> {
        fs::write(self.restarted(), now()?.to_string())?;
        Ok(())
    }
}

/// NTFS gives a file its space when its size is set, without writing it.
fn allocate(path: &Path) -> Result<()> {
    let show = || format!("Could not make {}", path.display());
    let mut options = OpenOptions::new();
    let file = options.write(true).create_new(true).open(path);
    let file = file.with_context(show)?;
    let made = file.set_len(RESERVE).and_then(|()| file.sync_all());
    let given = tree::get::<FILE_STANDARD_INFO>(&file, FileStandardInfo);
    drop(file);
    let result = made.with_context(show).and_then(|()| {
        let given = given.with_context(show)?.AllocationSize;
        ensure!(
            given >= RESERVE as i64,
            "The reserve got only {given} bytes"
        );
        Ok(())
    });
    if result.is_err() {
        files::delete(path)?;
    }
    result
}

pub const NOTICE: &str = "Notice";

/// For the tray, which waits for changes of this value: the kind, a time of `GetTickCount64`, and
/// the text, each on its own line.
fn notice(kind: &str, from_now: Duration, text: &str) -> Result<()> {
    let time = unsafe { GetTickCount64() } + from_now.as_millis() as u64;
    registry::note_running(NOTICE, &format!("{kind}\n{time}\n{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reserve_takes_its_space_at_once() {
        let folder = std::env::temp_dir().join(format!("rewind-reserve-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let free = || disk::space(&folder).unwrap().0;
        let file = folder.join("reserve");
        // Other tests make and delete big files at the same time.
        let taken = (0..5).any(|_| {
            let before = free();
            allocate(&file).unwrap();
            let after = free();
            println!("{before} {after}");
            files::delete(&file).unwrap();
            after + RESERVE / 4 * 3 < before
        });
        assert!(taken);
        fs::remove_dir_all(&folder).unwrap();
    }
}
