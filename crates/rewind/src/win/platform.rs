use super::{bcd, disk, files, load_config, locate, log, native, places, registry, vhd};
use crate::bcd::{CHANGES, session_name};
use crate::checks;
use crate::config::Config;
use anyhow::{Context, Result, bail};
use rewind_core::platform::Platform;
use rewind_core::status::Outcome;
use rewind_core::store::{self, Paths};
use rewind_core::types::{
    BootTarget, Booted, DiskId, DriveFacts, LayerId, Place, PlaceFacts, Session, State,
};
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

pub struct Win {
    pub paths: Paths,
    pub booted: Booted,
    config: Config,
}

impl Win {
    pub fn open() -> Result<Win> {
        let (root, booted) = locate()?;
        let root = root.context("Rewind is not set up on this PC. Run setup first.")?;
        let config = load_config(&root)?;
        let paths = Paths::new(root);
        if !paths.state().exists() {
            bail!("The setup of Rewind did not finish. Run \"uninstall --yes\", then setup again.");
        }
        Ok(Win {
            paths,
            booted,
            config,
        })
    }

    pub fn for_setup(paths: Paths, config: Config) -> Win {
        Win {
            paths,
            booted: Booted::Original,
            config,
        }
    }

    pub fn check_thaw_space(&self) -> Result<()> {
        // Thaw refuses to start from anything else, and explains why.
        let Booted::Session(session) = self.booted else {
            return Ok(());
        };
        let running = fs::metadata(self.paths.session(session)).map_or(0, |m| m.len());
        let (free, _) = disk::space(self.paths.root())?;
        checks::check_thaw_space(free, running, self.config.size_gb)
    }

    pub fn start_original_once(&mut self, restart: bool) -> Result<Outcome> {
        if self.booted == Booted::Original {
            bail!("This is the original Windows already.");
        }
        bcd().start_once(&self.config.original)?;
        if restart {
            self.reboot()?;
        }
        Ok(Outcome {
            ok: true,
            message: "The next start is the original Windows, once.".into(),
            will_restart: restart,
        })
    }

    fn not_running(&self, target: Booted) -> Result<()> {
        if self.booted == target {
            bail!("Refused to change the disk that Windows is running from: {target:?}");
        }
        Ok(())
    }
}

/// Customers should not find the original Windows drive in the Explorer. Whatever needs it next
/// gives it a letter again. While the PC is thawed it keeps the letter, because Windows would
/// remember the loss and could then not put its page file there.
impl Drop for Win {
    fn drop(&mut self) {
        if matches!(self.booted, Booted::Session(_)) {
            let hidden = disk::volume_of(self.paths.root()).and_then(|v| disk::hide(&v));
            if let Err(e) = hidden {
                log::write(
                    &self.paths,
                    &format!("The real disk keeps its letter: {e:#}"),
                );
            }
        }
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn must_exist(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("Missing file: {}", path.display());
    }
    Ok(())
}

impl Platform for Win {
    fn booted(&self) -> Result<Booted> {
        Ok(self.booted)
    }

    fn load_state(&self) -> Result<State> {
        store::load(&self.paths.state())
    }

    fn save_state(&mut self, state: &State) -> Result<()> {
        store::save(&self.paths.state(), state)?;
        files::flush_volume(self.paths.root())
    }

    fn session_used(&self) -> Result<bool> {
        registry::session_used()
    }

    fn mark_session_used(&mut self) -> Result<()> {
        registry::mark_session_used()
    }

    fn refresh_session(&mut self, session: Session, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Session(session))?;
        files::copy_safely(&self.paths.template(layer), &self.paths.session(session))
    }

    fn create_template(&mut self, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        let file = self.paths.layer(layer);
        must_exist(&file)?;
        vhd::create_child(&self.paths.template(layer), &file)?;
        // From here on, any change to the layer would break the disks built on it.
        files::set_read_only(&file, true)?;
        files::flush_volume(&file)
    }

    fn create_layer(&mut self, layer: LayerId, parent: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        files::delete(&self.paths.template(layer))?;
        let file = self.paths.layer(layer);
        files::copy_safely(&self.paths.template(parent), &file)?;
        bcd().ensure(CHANGES, &text(&file)).map(drop)
    }

    fn delete_layer(&mut self, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        let file = self.paths.layer(layer);
        bcd().remove_changes(&text(&file))?;
        files::delete(&self.paths.template(layer))?;
        files::delete(&file)?;
        files::flush_volume(&file)
    }

    fn set_default(&mut self, target: BootTarget) -> Result<()> {
        let bcd = bcd();
        let id = match target {
            BootTarget::Original => self.config.original.clone(),
            BootTarget::Session(session) => {
                let file = self.paths.session(session);
                must_exist(&file)?;
                bcd.ensure(session_name(session), &text(&file))?
            }
            BootTarget::Layer(layer) => {
                let file = self.paths.layer(layer);
                must_exist(&file)?;
                if self.paths.template(layer).exists() {
                    bail!(
                        "Layer {layer} is locked. Starting it would break every disk built on it."
                    );
                }
                bcd.ensure(CHANGES, &text(&file))?
            }
        };
        bcd.set_default(&id)?;
        bcd.remove_unused_changes()
    }

    fn drive_facts(&self, letter: char) -> Result<DriveFacts> {
        places::drive_facts(letter, &self.load_state()?.places, Some(self.paths.root()))
    }

    fn place_facts(&self, place: &Place) -> Result<PlaceFacts> {
        places::facts(place)
    }

    fn attach(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        places::attach(place, disk)
    }

    fn attach_throwaway(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        places::attach_throwaway(place, disk)
    }

    fn hide_originals(&mut self, place: &Place) -> Result<()> {
        places::hide_originals(place)
    }

    fn create_place_disk(&mut self, place: &Place, disk: DiskId, parent: DiskId) -> Result<()> {
        places::create_disk(place, disk, parent)
    }

    fn delete_place_disk(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        places::delete_disk(place, disk)
    }

    fn copy_in(&mut self, place: &Place) -> Result<u64> {
        places::copy_in(place)
    }

    fn copy_out(&mut self, place: &Place, disk: DiskId) -> Result<u64> {
        places::copy_out(place, disk)
    }

    fn delete_originals(&mut self, place: &Place) -> Result<u64> {
        places::delete_originals(place)
    }

    fn catch_up(&mut self, place: &Place) -> Result<()> {
        places::catch_up(place)
    }

    fn catch_up_out(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        places::catch_up_out(place, disk)
    }

    fn show_originals(&mut self, place: &Place) -> Result<()> {
        places::show_originals(place)
    }

    fn check_copy_out(&self, place: &Place, disk: DiskId) -> Result<()> {
        places::check_copy_out(place, disk)
    }

    fn put_back(&mut self, place: &Place) -> Result<()> {
        places::put_back(place)
    }

    fn delete_place_files(&mut self, place: &Place) -> Result<()> {
        places::delete_files(place)
    }

    fn reboot(&mut self) -> Result<()> {
        // Early in the start of Windows a restart can be refused for a while.
        let mut tries = 0;
        loop {
            let Err(e) = native(
                "shutdown.exe",
                &["/r", "/t", "5", "/c", "Rewind is restarting this PC."],
            ) else {
                return Ok(());
            };
            tries += 1;
            if tries == 20 {
                return Err(e).context("Windows refused to restart");
            }
            thread::sleep(Duration::from_secs(3));
        }
    }
}
