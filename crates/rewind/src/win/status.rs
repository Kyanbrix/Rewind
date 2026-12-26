use super::platform::space_facts;
use super::{disk, is_admin, load_config, locate, places, registry, system_drive};
use crate::checks::{self, GB, Space};
use crate::cli::DRIVES;
use crate::config::Config;
use crate::names::{self, CONFIG, FOLDER};
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use rewind_core::status::{Protection, Status};
use rewind_core::store::{self, Paths};
use rewind_core::types::{Booted, State};
use std::path::{Path, PathBuf};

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
    let used = matches!(booted, Booted::Session(_)) && registry::session_used()?;
    let mut status = engine::status(None, booted, used);
    let mut space = Space::Enough;
    if root.is_none() && DRIVES {
        // For the choice during setup.
        engine::fill_places(&mut status, None, &places::all_drives(&[], None), &[], &[]);
    }
    if let Some(root) = &root {
        match load(root) {
            Ok((state, config)) => {
                status = engine::status(Some(&state), booted, used);
                status.password_set = config.password_set;
                if booted == Booted::Original
                    && checks::fell_back(config.original_asked, registry::last_stop())
                {
                    problem = Some(FELL_BACK.into());
                }
                let (free, need) = space_facts(root, &config, booted)?;
                space = checks::space(free, need);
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
            Err(e) => problem = Some(format!("{e:#}")),
        }
    }
    if problem.is_some() {
        status.protection = Protection::Problem;
        status.problem = problem;
    }
    match space {
        Space::Enough => {}
        Space::Low(text) => status.warning = Some(text),
        // Somebody at the original Windows wants to be there. `Problem` would say otherwise.
        Space::Full(text) if status.protection == Protection::Original => {
            status.warning = Some(text);
        }
        Space::Full(text) => {
            status.protection = Protection::Problem;
            status.problem = Some(match status.problem.take() {
                Some(other) => format!("{other} {text}"),
                None => text,
            });
        }
    }
    status.windows = checks::windows_name(
        registry::build(),
        &registry::edition(),
        &registry::version(),
    );
    status.secure_boot = registry::secure_boot();
    let folder = root.unwrap_or_else(|| format!(r"{}\", system_drive()).into());
    status.free_gb = disk::space(&folder)?.0 / GB;
    Ok(status)
}

fn load(root: &Path) -> Result<(State, Config)> {
    let config = load_config(root)?;
    let path = Paths::new(root).state();
    if !path.exists() {
        bail!("The setup of Rewind did not finish. Run uninstall, then setup again.");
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
