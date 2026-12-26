use super::{
    bcd, disk, files, load_config, locate, log, native, now, places, registry, save_config,
    system_drive, vhd,
};
use crate::bcd::{CHANGES, session_name};
use crate::checks::{self, Need};
use crate::config::Config;
use anyhow::{Context, Result, bail};
use rewind_core::platform::Platform;
use rewind_core::status::Outcome;
use rewind_core::store::{self, Paths};
use rewind_core::types::{
    BootTarget, Booted, DiskId, DriveFacts, LayerId, Place, PlaceFacts, Session, State,
};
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

    /// Free bytes on the real disk, and how many the next starts need.
    pub fn space(&self) -> Result<(u64, Need)> {
        space_facts(self.paths.root(), &self.config, self.booted)
    }

    /// To be called before a thaw. Refuses if the disk is too full for it.
    pub fn prepare_thaw(&mut self) -> Result<()> {
        // Thaw refuses to start from anything else, and explains why.
        if !matches!(self.booted, Booted::Session(_)) {
            return Ok(());
        }
        let (free, need) = self.space()?;
        checks::check_thaw_space(free, need)?;
        self.config.free_before_thaw = free_at_start();
        save_config(self.paths.root(), &self.config)
    }

    /// Repair makes all other disks again, and checks them then.
    pub fn check_layers(&self) -> Result<()> {
        for layer in self.load_state()?.layers {
            if let Some(parent) = layer.parent {
                vhd::check_parent(&self.paths.layer(layer.id), &self.paths.layer(parent))?;
            }
        }
        Ok(())
    }

    pub fn start_original_once(&mut self, restart: bool) -> Result<Outcome> {
        if self.booted == Booted::Original {
            bail!("This is the original Windows already.");
        }
        // First, or an original Windows that was wanted could look like a failure.
        self.config.original_asked = now()?;
        save_config(self.paths.root(), &self.config)?;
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

/// Free bytes on the real disk, and how many the next starts need. Works for every account.
pub fn space_facts(root: &Path, config: &Config, booted: Booted) -> Result<(u64, Need)> {
    // Thawed changes add up over several starts.
    let before = match booted {
        Booted::Original => None,
        Booted::Session(_) => free_at_start(),
        Booted::Layer(_) => config.free_before_thaw.or_else(free_at_start),
    };
    let changed = match before {
        Some(before) => before.saturating_sub(free_inside()?),
        None => 0,
    };
    let need = checks::need(booted == Booted::Original, changed, config.size_gb);
    Ok((disk::space(root)?.0, need))
}

fn free_inside() -> Result<u64> {
    Ok(disk::space(Path::new(&format!(r"{}\", system_drive())))?.0)
}

const FREE_AT_START: &str = "FreeAtStart";

pub fn note_free_at_start() -> Result<()> {
    registry::note_running(FREE_AT_START, &free_inside()?.to_string())
}

fn free_at_start() -> Option<u64> {
    registry::running(FREE_AT_START)?.parse().ok()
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
        registry::mark_session_used()?;
        files::flush_device(&system_drive())
    }

    fn refresh_session(&mut self, session: Session, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Session(session))?;
        let (template, layer) = (self.paths.template(layer), self.paths.layer(layer));
        vhd::copy_child(&template, &self.paths.session(session), &layer)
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
        vhd::copy_child(
            &self.paths.template(parent),
            &file,
            &self.paths.layer(parent),
        )?;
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
