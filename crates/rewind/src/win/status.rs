use super::platform::{DAMAGED, space_facts};
use super::{
    accounts, disk, is_admin, load_config, locate, page_file, places, registry, system_drive,
};
use crate::checks::{self, GB, Space, warn};
use crate::cli::DRIVES;
use crate::config::Config;
use crate::names::{self, CONFIG, FOLDER};
use crate::watch;
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use rewind_core::status::{Protection, Service, Status};
use rewind_core::store::{self, Paths};
use rewind_core::types::{Booted, Mode, State};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::System::SystemInformation::GetTickCount64;

const FELL_BACK: &str = "Rewind did not start, so this PC runs the original Windows and is not protected. \
    Do not let customers use it. Restart the PC. If this comes back, repair Rewind.";

pub fn read() -> Result<Status> {
    let mut problem = registry::running("Problem");
    // Asking bcdedit would need a letter for the real disk.
    let found = if is_admin() && registry::running("Folder").is_none() {
        locate()
    } else {
        locate_without_rights()
    };
    let (root, booted) = found.unwrap_or_else(|e| {
        problem = Some(format!("{e:#}"));
        (None, Booted::Original)
    });
    let service = match registry::running(registry::PREPARED).as_deref() {
        None => Service::Working,
        Some(registry::RESTARTING) => Service::Restarting,
        Some(_) => Service::Done,
    };
    let mut status = engine::status(None, booted, service);
    let mut space = Space::Enough;
    let has_password = |config: &Config| {
        let accounts = config.accounts.as_ref();
        accounts.is_some_and(|accounts| !accounts.changed.is_empty())
    };
    if root.is_none() && DRIVES {
        // For the choice during setup.
        engine::fill_places(&mut status, None, &places::all_drives(&[], None), &[], &[]);
    }
    if let Some(root) = &root {
        match load(root, booted) {
            Ok((state, config)) => {
                status = engine::status(Some(&state), booted, service);
                if status.protection == Protection::Finishing
                    && checks::finishing_too_long(booted, uptime(), state_age(root))
                {
                    status.protection = Protection::Problem;
                    status.problem = Some(checks::FINISHING_TOO_LONG.into());
                }
                status.password_set = config.password_set;
                status.original_password_set = has_password(&config);
                status.start_menu = config.menu.is_some();
                if booted == Booted::Original
                    && config.accounts.is_some()
                    && let Some(text) = accounts::open_text()
                {
                    warn(&mut status, text);
                }
                if booted == Booted::Original
                    && checks::fell_back(config.original_asked, registry::last_stop())
                {
                    problem = Some(FELL_BACK.into());
                }
                if let (Mode::Maintenance(n), Some(damaged)) = (state.mode, config.damaged_layer)
                    && n == damaged
                {
                    problem = Some(match problem.take() {
                        Some(other) => format!("{other} {DAMAGED}"),
                        None => DAMAGED.into(),
                    });
                }
                if let Some(text) = page_file::missing(booted) {
                    warn(&mut status, text);
                }
                // The state matters more than the number.
                match space_facts(root, &config, booted) {
                    // Nobody can act on it now, and the restart can give space back.
                    _ if service == Service::Restarting => {}
                    Ok((free, need)) => space = checks::space(free, need),
                    Err(e) => warn(&mut status, format!("{e:#}.")),
                }
                let seen: Vec<_> = (state.places.iter())
                    .filter_map(|p| Some((p.id, places::facts(p).ok()?)))
                    .collect();
                let drives = if DRIVES {
                    places::all_drives(&state.places, Some(root))
                } else {
                    vec![]
                };
                let outside: Vec<_> = (config.keep_outside.iter())
                    .map(|folder| format!(r"C:\{folder}"))
                    .collect();
                engine::fill_places(&mut status, Some(&state), &drives, &seen, &outside);
            }
            Err(e) => {
                problem = Some(format!("{e:#}"));
                // The password comes first in setup, and uninstall asks for it.
                let config = load_config(root).ok();
                status.password_set = config.as_ref().is_some_and(|c| c.password_set);
                status.original_password_set = config.as_ref().is_some_and(has_password);
                status.start_menu = config.is_some_and(|c| c.menu.is_some());
            }
        }
    }
    if problem.is_some() {
        status.protection = Protection::Problem;
        status.problem = problem;
    }
    checks::add_space(&mut status, space);
    status.windows = checks::windows_name(
        registry::build(),
        &registry::edition(),
        &registry::version(),
    );
    status.secure_boot = registry::secure_boot();
    let folder = root.unwrap_or_else(|| format!(r"{}\", system_drive()).into());
    match disk::space(&folder) {
        Ok((free, _)) => {
            status.free_gb = free / GB;
            let wanted = registry::running(registry::ROOM_NEEDED);
            if let Some(wanted) = wanted.and_then(|bytes| bytes.parse().ok()) {
                status.protection = Protection::Problem;
                let mut text = checks::stays_until_room(wanted, free);
                if let Some(why) = registry::running(registry::WHY_NOT_LOCKED) {
                    text = format!("{text} {why}");
                }
                status.problem = Some(text);
            }
            if registry::running(registry::DISK_FULL).is_some_and(|note| !note.is_empty()) {
                if matches!(booted, Booted::Layer(_)) {
                    warn(&mut status, watch::owner_text(free));
                } else {
                    status.protection = Protection::Problem;
                    status.problem = Some({
                        let page_file = page_file::can_grow(&folder, booted).unwrap_or(0);
                        watch::stuck_text(free, page_file)
                    });
                }
            }
        }
        Err(e) => status.warning = status.warning.or(Some(format!("{e:#}."))),
    }
    Ok(status)
}

pub fn uptime() -> Duration {
    Duration::from_millis(unsafe { GetTickCount64() })
}

fn state_age(root: &Path) -> Option<Duration> {
    let saved = Paths::new(root).state().metadata().ok()?.modified().ok()?;
    saved.elapsed().ok()
}

/// `rewind-ui.exe` looks for the first words.
const UNFINISHED: &str = "The setup of Rewind did not finish. Run uninstall, then setup again.";

fn load(root: &Path, booted: Booted) -> Result<(State, Config)> {
    let config = load_config(root)?;
    let path = Paths::new(root).state();
    if !path.exists() || (booted == Booted::Original && !config.setup_done) {
        bail!(UNFINISHED);
    }
    Ok((store::load(&path)?, config))
}

/// The original Windows has the Rewind folder on its own drive, and a virtual disk never does.
/// Inside Rewind, the service left a note of what was started.
pub fn locate_without_rights() -> Result<(Option<PathBuf>, Booted)> {
    let has_rewind = |drive: &String| Path::new(&format!(r"{drive}\{FOLDER}\{CONFIG}")).exists();
    let system = system_drive();
    if has_rewind(&system) {
        return Ok((Some(format!(r"{system}\{FOLDER}").into()), Booted::Original));
    }
    if let Some(root) = registry::running("Folder") {
        let from = registry::running("BootedFrom").unwrap_or_default();
        let booted =
            names::booted_from(&from).context("The note of the Rewind service makes no sense")?;
        return Ok((Some(root.into()), booted));
    }
    if disk::fixed_drives().iter().any(has_rewind) {
        bail!(
            "The Rewind service has not started yet. Try again in a minute, or as administrator."
        );
    }
    Ok((None, Booted::Original))
}
