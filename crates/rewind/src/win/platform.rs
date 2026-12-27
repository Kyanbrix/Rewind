use super::status::uptime;
use super::{
    accounts, bcd, bcd_of, disk, files, load_config, locate, log, native, now, page_file, places,
    powershell, registry, save_config, say, small, system_drive, vhd, watch,
};
use crate::bcd::{CHANGES, SHOWN_ORIGINAL, session_name};
use crate::checks::{self, Kept, Need};
use crate::config::Config;
use crate::seal;
use crate::vhdx;
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use rewind_core::platform::{CannotLock, Platform};
use rewind_core::status::Outcome;
use rewind_core::store::{self, Paths};
use rewind_core::types::{
    BootTarget, Booted, DiskId, DriveFacts, LayerId, Mode, Place, PlaceFacts, Session, State,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

pub struct Win {
    pub paths: Paths,
    pub booted: Booted,
    pub config: Config,
}

impl Win {
    pub fn open() -> Result<Win> {
        let (root, booted) = locate()?;
        let root = root.context("Rewind is not set up on this PC. Run setup first.")?;
        let config = load_config(&root)?;
        let paths = Paths::new(root);
        log::start(&paths);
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

    pub fn note_setup_done(&mut self) -> Result<()> {
        self.config.setup_done = true;
        save_config(self.paths.root(), &self.config)
    }

    /// While the PC is thawed, Windows can want to start something else once to finish an update.
    /// Locking the layer in would replace that, and the update would stay half done for good.
    pub fn check_next_start(&self) -> Result<()> {
        let is_layer = matches!(self.booted, Booted::Layer(_));
        if is_layer && self.config.menu.is_some() && bcd().next_is_taken()? {
            bail!(
                "Windows has something to finish at the next restart, such as an update. Restart this PC first, then freeze it."
            );
        }
        Ok(())
    }

    /// Setup does this too. Repair does it again, in case somebody changed it.
    pub fn prepare_menu(&self) -> Result<()> {
        match self.config.menu {
            Some(_) if self.booted == Booted::Original => bcd().prepare_menu(&self.config.original),
            _ => Ok(()),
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
        let state = self.load_state()?;
        let (Mode::Frozen(n) | Mode::Maintenance(n) | Mode::Commit(n)) = state.mode;
        // Dropped layers can be deleted already.
        let used = state.chain(n);
        for layer in state.layers.iter().filter(|l| used.contains(&l.id)) {
            if let Some(parent) = layer.parent {
                vhd::check_parent(&self.paths.layer(layer.id), &self.paths.layer(parent))?;
            }
        }
        Ok(())
    }

    /// Errors in this layer would be in every session. If the PC is not thawed there is nothing to
    /// check, and `freeze` refuses.
    pub fn check_before_freeze(&mut self) -> Result<()> {
        let Booted::Layer(n) = self.booted else {
            return Ok(());
        };
        if self.load_state()?.mode != Mode::Maintenance(n) {
            return Ok(());
        }
        say("Checking the disk for errors. This can take a few minutes...");
        // Without /scan, it finds errors that are not there while Windows runs. The first scan can
        // repair something.
        let drive = system_drive();
        let scan = || native("chkdsk.exe", &[&drive, "/scan", "/perf"]);
        let result = scan().or_else(|_| scan());
        // chkdsk ends the same way when it could not look.
        let is_certain = result.is_err() && has_errors(&drive)?;
        let damaged = is_certain.then_some(n);
        if self.config.damaged_layer != damaged {
            self.config.damaged_layer = damaged;
            save_config(self.paths.root(), &self.config)?;
        }
        match result {
            Ok(_) => Ok(()),
            Err(e) if is_certain => {
                log::write(&self.paths, &format!("{e:#}"));
                bail!(DAMAGED)
            }
            Err(e) => Err(e.context("The disk could not be checked, so this PC was not frozen")),
        }
    }

    /// From the original Windows this also works on a full disk.
    pub fn discard(&mut self, restart: bool) -> Result<Outcome> {
        let state = self.load_state()?;
        let dropped = match (state.mode, self.booted) {
            (Mode::Maintenance(n) | Mode::Commit(n), Booted::Original) => n,
            _ => return engine::discard(self, restart),
        };
        files::delete(&watch::reserve(&self.paths))?;
        if state.mode == Mode::Maintenance(dropped) {
            // After a power cut while thawing, one of the sessions can still be the default. The
            // layer can be missing, but the original Windows is always there.
            self.set_default(BootTarget::Layer(dropped))
                .or_else(|_| self.set_default(BootTarget::Original))?;
            // Nothing starts from these while the PC is thawed, and they are made again now.
            files::delete(&self.paths.session(Session::A))?;
            files::delete(&self.paths.session(Session::B))?;
        }
        let mut outcome = engine::discard(self, false)?;
        if !outcome.ok {
            return Ok(outcome);
        }
        // A full layer can be what fills the disk. Otherwise the next start would delete it.
        self.delete_layer(dropped)?;
        let free = disk::space(self.paths.root())?.0;
        let needed = checks::restart_room(self.config.size_gb, self.config.sessions_grow);
        if free < needed {
            outcome.message = format!(
                "The thawed changes are dropped. The disk is still too full, so the PC does not \
                 restart. {} Then restart the PC.",
                checks::make_room(needed, free)
            );
        } else if restart {
            self.reboot()?;
            outcome.message = "The thawed changes are dropped. The PC is restarting.".into();
            outcome.will_restart = true;
        }
        Ok(outcome)
    }

    /// The template for sessions that take only the space they use.
    fn small(&self, layer: LayerId) -> PathBuf {
        self.paths.disks().join(format!("small-{layer}.vhdx"))
    }

    fn delete_small(&self, layer: LayerId) -> Result<()> {
        let small = self.small(layer);
        // An unfinished one can be open until the next restart, and is of no use to anybody.
        let _ = files::delete(&files::temporary(&small));
        delete_sealed(&small)
    }

    fn make_template(&self, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        let (template, file) = (self.paths.template(layer), self.paths.layer(layer));
        vhd::create_child(&template, &file)?;
        write_seal(&template)
    }

    /// What a template contains would be in every later session, so it is made again if something
    /// else changed it. It is small: reading it takes much less time than a start of Windows.
    pub fn template(&self, layer: LayerId) -> Result<PathBuf> {
        let template = self.paths.template(layer);
        if !seal::is_like(&template, &template) {
            self.log_changed(&template);
            self.make_template(layer)?;
        }
        Ok(template)
    }

    fn session_template(&self, layer: LayerId) -> Result<PathBuf> {
        let small = self.small(layer);
        if small.exists() && !seal::is_like(&small, &small) {
            self.log_changed(&small);
            self.template(layer)?;
            self.create_small(layer)?;
        }
        if small.exists() {
            return Ok(small);
        }
        self.template(layer)
    }

    fn log_changed(&self, file: &Path) {
        let text = format!(
            "{} is missing, or not as Rewind made it. Making it again.",
            file.display()
        );
        log::write(&self.paths, &text);
    }

    /// For the moment before Windows stops: something may have changed what the last start or
    /// command prepared.
    pub fn check_before_stop(&mut self) -> Result<()> {
        let state = self.load_state()?;
        let Some(target) = checks::next_start(&state, self.booted) else {
            return Ok(());
        };
        let file = match target {
            BootTarget::Session(session) => {
                let (file, layer) = (self.paths.session(session), state.session_layer);
                let templates = [self.small(layer), self.paths.template(layer)];
                if !templates.iter().any(|t| seal::is_like(&file, t)) {
                    self.log_changed(&file);
                    self.refresh_session(session, layer)?;
                }
                file
            }
            BootTarget::Layer(layer) => self.paths.layer(layer),
            BootTarget::Original => return Ok(()),
        };
        // Only the default: Windows or the owner can want something else once.
        if !bcd_of(&self.config).default_starts(&text(&file))? {
            log::write(
                &self.paths,
                "Something else changed what starts next. Putting it back.",
            );
            self.set_default(target)?;
        }
        Ok(())
    }

    /// A try that hangs also holds up a restart, and then somebody may switch the PC off. So the tries are counted on the real disk, and only `repair` goes on after the last.
    fn try_small(&self, small: &Path, layer: LayerId) -> Result<()> {
        const LAST: u32 = 2;
        let note = self.paths.root().join("small-tries");
        let write = |tries: u32| -> Result<()> {
            fs::write(&note, tries.to_string())?;
            files::flush_volume(&note)
        };
        let tries = fs::read_to_string(&note).ok();
        let tries = tries.and_then(|text| text.parse().ok()).unwrap_or(0);
        if tries >= LAST && self.booted != Booted::Original {
            bail!("Earlier tries did not finish. Repair tries it again");
        }
        write(tries + 1).context("Could not note this try")?;
        let made = small::make(small, &self.paths.template(layer), &self.paths.layer(layer));
        match &made {
            Err(e) if small::never_came_back(e) => write(LAST)?,
            _ => files::delete(&note)?,
        }
        made?;
        write_seal(small)
    }

    /// Without it, sessions take their full size, if there is room for that.
    fn create_small(&self, layer: LayerId) -> Result<()> {
        let small = self.small(layer);
        if !self.config.sessions_grow {
            return delete_sealed(&small);
        }
        say("Making small sessions. This can take a few minutes. Do not switch off this PC...");
        let Err(e) = self.try_small(&small, layer) else {
            return Ok(());
        };
        log::write(
            &self.paths,
            &format!("Could not make small sessions: {e:#}"),
        );
        if e.is::<CannotLock>() {
            return Err(e);
        }
        let free = disk::space(self.paths.root())?.0;
        if !checks::full_size_fits(free, 0, self.config.size_gb) {
            let needed = checks::restart_room(self.config.size_gb, false);
            bail!(CannotLock(format!(
                "Small sessions could not be made, and there is no room for big ones. {}",
                checks::make_room(needed, free)
            )));
        }
        log::write(&self.paths, "Sessions take their full size.");
        delete_sealed(&small)
    }

    /// A full disk damages a thawed layer that did not take its full size at its start.
    pub fn check_thawed_size(&self) -> Result<()> {
        let Booted::Layer(n) = self.booted else {
            return Ok(());
        };
        if !registry::disks_grow("SYSTEM") {
            return Ok(());
        }
        registry::note_running(registry::LAYER_GROWS, "yes")?;
        let free = disk::space(self.paths.root())?.0;
        let already = fs::metadata(self.paths.layer(n))?.len();
        let next = if checks::full_size_fits(free, already, self.config.size_gb) {
            registry::let_disks_grow("SYSTEM", false)?;
            "Restart the PC before you change anything."
        } else {
            "There is no room for it on the real disk. Delete the changes, make room, and thaw again."
        };
        let text = format!("The space for the thawed changes is not reserved. {next}");
        log::write(&self.paths, &text);
        registry::note_running("Problem", &text)
    }

    /// For an owner who forgot the password.
    pub fn restart_into_menu(&mut self, restart: bool) -> Result<Outcome> {
        let state = self.load_state()?;
        let next = checks::check_menu(&state, self.booted, &self.config, uptime())?;
        let bcd = bcd_of(&self.config);
        // `rewind-ui.exe` looks for the first words.
        if bcd.next_is_taken()? {
            bail!(
                "Something else is waiting for the next start, such as an update of Windows. Restart this PC first, then try again."
            );
        }
        self.set_default(next)?;
        bcd.show_menu_next()?;
        if restart {
            self.reboot()?;
        }
        Ok(Outcome {
            ok: true,
            message: format!(
                "The next start shows the boot menu for a few seconds. Choose \"{}\" there.",
                SHOWN_ORIGINAL
            ),
            will_restart: restart,
        })
    }

    /// Only a command in the original Windows can find this out, and `restart_into_menu` needs it.
    pub fn note_open_accounts(&mut self) -> Result<()> {
        if self.booted != Booted::Original || self.config.menu.is_none() {
            return Ok(());
        }
        let open = accounts::look_again()?;
        if self.config.original_open != open {
            self.config.original_open = open;
            save_config(self.paths.root(), &self.config)?;
        }
        Ok(())
    }

    pub fn start_original_once(&mut self, restart: bool) -> Result<Outcome> {
        if self.booted == Booted::Original {
            bail!("This is the original Windows already.");
        }
        // First, or an original Windows that was wanted could look like a failure.
        self.config.original_asked = now()?;
        // Certain now, even if the power went right before setup could note it.
        self.config.setup_done = true;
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

/// `rewind-ui.exe` looks for the first sentence.
pub const DAMAGED: &str = "The changes since the last thaw are damaged. Windows found errors on their \
    disk, so they cannot be frozen. Delete them, and thaw again.";

/// What the last scan left to repair. Not from the text of chkdsk, which is in the language of Windows.
fn has_errors(drive: &str) -> Result<bool> {
    let letter = drive.trim_end_matches(':');
    let found = powershell(&format!(
        "(Get-CimInstance -Namespace root/Microsoft/Windows/Storage -ClassName MSFT_Volume | \
         Where-Object DriveLetter -eq '{letter}').CimInstanceProperties['HealthStatus'].Value"
    ))?;
    // 0 is healthy, 1 wants a scan, 2 and 3 want a repair.
    Ok(matches!(found.as_str(), "2" | "3"))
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
    let mut need = checks::need(
        booted == Booted::Original,
        changed,
        config.size_gb,
        page_file::can_grow(root, booted)?,
    );
    // Only for the text, so an error must not hide the numbers. Customers may not read the disks.
    need.kept = match booted {
        Booted::Original => kept(&Paths::new(root)).unwrap_or(None),
        _ => registry::running(KEPT).and_then(|note| {
            let (bytes, in_last) = note.split_once(' ')?;
            Some(Kept {
                bytes: bytes.parse().ok()?,
                in_last: in_last.parse().ok()?,
            })
        }),
    };
    Ok((disk::space(root)?.0, need))
}

fn open_layer(paths: &Paths, layer: LayerId) -> Result<(u64, fs::File)> {
    let show = || format!("Could not open layer {layer}");
    let file = fs::File::open(paths.layer(layer)).with_context(show)?;
    Ok((file.metadata().with_context(show)?.len(), file))
}

const KEPT: &str = "KeptByLayers";

/// Locked layers do not change while Windows runs, so once per start is enough.
pub fn note_kept(paths: &Paths) -> Result<()> {
    match kept(paths)? {
        Some(kept) => registry::note_running(KEPT, &format!("{} {}", kept.bytes, kept.in_last)),
        None => registry::note_running(KEPT, ""),
    }
}

fn kept(paths: &Paths) -> Result<Option<Kept>> {
    let state = store::load(&paths.state())?;
    let n = state.layer();
    let is_frozen = state.mode == Mode::Frozen(n);
    let unused = |id: LayerId| -> Result<u64> {
        let (size, mut file) = open_layer(paths, id)?;
        vhdx::unused_end(&mut file, size).with_context(|| format!("Could not look at layer {id}"))
    };
    // A thawed layer has its full size while it runs, and gets smaller when it is closed.
    let locked = state.chain(n).into_iter().skip(usize::from(!is_frozen));
    let layers = locked.map(unused).collect::<Result<Vec<_>>>()?;
    Ok(Kept::new(&layers, is_frozen))
}

/// Asked in the Windows folder, which every account can read.
fn free_inside() -> Result<u64> {
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Ok(disk::space(Path::new(&windows))?.0)
}

const FREE_AT_START: &str = "FreeAtStart";

pub fn note_free_at_start() -> Result<()> {
    registry::note_running(FREE_AT_START, &free_inside()?.to_string())
}

fn free_at_start() -> Option<u64> {
    registry::running(FREE_AT_START)?.parse().ok()
}

/// Customers should not find the original Windows drive in the Explorer. Whatever needs it next
/// gives it a letter again.
impl Drop for Win {
    fn drop(&mut self) {
        if matches!(self.booted, Booted::Session(_)) {
            let hidden =
                disk::volume_of(self.paths.root()).and_then(|v| disk::hide_until_restart(&v));
            if let Err(e) = hidden {
                log::write(
                    &self.paths,
                    &format!(
                        "Could not take the letter of the real disk away until the next start: {e:#}"
                    ),
                );
            }
        }
    }
}

/// If the power goes before this, the file does not fit an older note and is made again.
fn write_seal(file: &Path) -> Result<()> {
    let digest =
        seal::digest(file).with_context(|| format!("Could not read {}", file.display()))?;
    files::write_safely(&seal::note_of(file), digest.as_bytes())
}

fn delete_sealed(file: &Path) -> Result<()> {
    files::delete(file)?;
    files::delete(&seal::note_of(file))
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

    fn closed_cleanly(&self, layer: LayerId) -> Result<bool> {
        // Something may be built on it already, and then it must never start again.
        if self.paths.template(layer).exists() {
            return Ok(true);
        }
        let found = open_layer(&self.paths, layer).and_then(|(size, mut file)| {
            let unused = vhdx::unused_end(&mut file, size)?;
            Ok((unused, vhdx::has_open_log(&mut file)?))
        });
        let (was_closed, text) = match &found {
            Ok((unused, has_log)) => {
                let was_closed = *unused < vhdx::MUCH;
                let text = if was_closed { "was" } else { "was not" };
                let (mb, log) = (unused >> 20, if *has_log { "open" } else { "closed" });
                (
                    was_closed,
                    format!("{text} closed cleanly: {mb} MB unused at its end, its log is {log}"),
                )
            }
            Err(e) => (true, format!("could not be checked: {e:#}")),
        };
        log::write(&self.paths, &format!("Layer {layer} {text}."));
        Ok(was_closed)
    }

    fn refresh_session(&mut self, session: Session, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Session(session))?;
        let (template, file) = (self.session_template(layer)?, self.paths.layer(layer));
        vhd::copy_child(&template, &self.paths.session(session), &file)
    }

    fn create_template(&mut self, layer: LayerId) -> Result<()> {
        let file = self.paths.layer(layer);
        must_exist(&file)?;
        self.make_template(layer)?;
        self.create_small(layer)?;
        // From here on, any change to the layer would break the disks built on it.
        files::set_read_only(&file, true)?;
        files::flush_volume(&file)
    }

    fn unlock_layer(&mut self, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        let file = self.paths.layer(layer);
        delete_sealed(&self.paths.template(layer))?;
        self.delete_small(layer)?;
        // On an error the PC stays in its session, and tries to lock the layer in at every start.
        files::delete(&watch::reserve(&self.paths))?;
        let free = disk::space(self.paths.root())?.0;
        let holds = fs::metadata(&file)?.len();
        if let Some(wanted) = checks::missing_way_back(free, holds, self.config.size_gb) {
            if matches!(self.booted, Booted::Session(_)) {
                registry::note_running(registry::ROOM_NEEDED, &wanted.to_string())?;
            }
            bail!(checks::no_way_back(wanted, free));
        }
        files::set_read_only(&file, false)?;
        files::flush_volume(&file)
    }

    fn create_layer(&mut self, layer: LayerId, parent: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        delete_sealed(&self.paths.template(layer))?;
        let file = self.paths.layer(layer);
        vhd::copy_child(&self.template(parent)?, &file, &self.paths.layer(parent))?;
        bcd_of(&self.config).ensure(CHANGES, &text(&file)).map(drop)
    }

    fn delete_layer(&mut self, layer: LayerId) -> Result<()> {
        self.not_running(Booted::Layer(layer))?;
        let file = self.paths.layer(layer);
        bcd().remove_changes(&text(&file))?;
        delete_sealed(&self.paths.template(layer))?;
        self.delete_small(layer)?;
        files::delete(&file)?;
        files::flush_volume(&file)
    }

    fn set_default(&mut self, target: BootTarget) -> Result<()> {
        let bcd = bcd_of(&self.config);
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
        restart()
    }
}

pub fn restart() -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::super::lock::Lock;
    use super::*;
    use std::time::Instant;

    fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let result = work();
        println!("{what}: {:.3} s", start.elapsed().as_secs_f32());
        result
    }

    /// Does not change the files that the PC starts from.
    #[test]
    #[ignore = "needs a running session of Rewind and administrator rights"]
    fn a_changed_template_can_be_made_again_in_a_session() {
        let _lock = Lock::take().unwrap();
        let win = Win::open().unwrap();
        let layer = win.load_state().unwrap().session_layer;
        let template = win.paths.template(layer);
        let size = fs::metadata(&template).unwrap().len();
        println!("{} has {} KB", template.display(), size >> 10);
        assert!(timed("Checking it", || seal::is_like(&template, &template)));

        // This Windows runs from a child of the same layer.
        let new = win.paths.disks().join("test-template.vhdx");
        let made = timed("Making another", || {
            vhd::create_child(&new, &win.paths.layer(layer)).and_then(|()| write_seal(&new))
        });
        let is_noticed = made.is_ok().then(|| {
            let is_whole = seal::is_like(&new, &new);
            fs::OpenOptions::new()
                .append(true)
                .open(&new)
                .and_then(|mut file| std::io::Write::write_all(&mut file, &[1]))
                .unwrap();
            is_whole && !seal::is_like(&new, &new)
        });
        delete_sealed(&new).unwrap();
        made.unwrap();
        assert_eq!(is_noticed, Some(true));
    }

    #[test]
    #[ignore = "needs a running session of Rewind and administrator rights"]
    fn the_check_before_a_stop_finds_nothing_to_repair() {
        let _lock = Lock::take().unwrap();
        let mut win = timed("Opening", || Win::open().unwrap());
        let log = win.paths.root().join("rewind.log");
        let before = fs::metadata(&log).unwrap().len();
        timed("The check", || win.check_before_stop().unwrap());
        assert_eq!(
            fs::metadata(&log).unwrap().len(),
            before,
            "it wrote to the log"
        );
    }
}
