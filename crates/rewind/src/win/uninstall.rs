use super::owner::{self, Source};
use super::platform::Win;
use super::{
    bcd, done, files, load_config, log, native, places, powershell, registry, save_config,
    system_drive, vhd,
};
use crate::cli::Command;
use crate::config::Config;
use crate::names::{CONFIG, FOLDER, PROGRAMS};
use crate::password::Caller;
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use rewind_core::status::Outcome;
use rewind_core::store::Paths;
use std::fs;
use std::path::PathBuf;

pub fn run(yes: bool, source: Source) -> Result<Outcome> {
    let entry = bcd()
        .current()
        .context("Could not read what Windows started from")?;
    if !entry.vhds.is_empty() {
        bail!(
            "Start the original Windows first: run \"rewind original\". Then run uninstall there."
        );
    }
    let root = PathBuf::from(format!(r"{}\{FOLDER}", system_drive()));
    if !root.exists() {
        bail!("Rewind is not set up on this PC.");
    }
    if !yes {
        bail!(
            "This deletes the Windows inside Rewind with everything installed in it. The original Windows and the folders kept outside stay. Nothing was changed. Add --yes to do it."
        );
    }
    let paths = Paths::new(root);
    if paths.root().join(CONFIG).exists() {
        let config = load_config(paths.root())?;
        // A setup that stopped before it saved a password must still be removable.
        if owner::exists(paths.root()) || paths.state().exists() {
            let passwords = source.ask(&Command::Uninstall { yes }, Caller::Admin)?;
            owner::unlock(paths.root(), &passwords, Caller::Admin)?;
        }
        undo(&paths, config)?;
        return Ok(done(
            "Rewind is removed. The PC starts the original Windows as before.",
        ));
    }
    // Setup writes its config before it changes anything else, so there is nothing to put back.
    if paths.layer(0).exists() {
        bail!(
            "{CONFIG} is missing from {}, so the old settings are unknown. Nothing was changed.",
            paths.root().display()
        );
    }
    remove_files(&paths)?;
    Ok(done("Removed an unfinished setup."))
}

/// Puts everything back. Can be repeated after a power cut, because the config is removed last.
pub fn undo(paths: &Paths, mut config: Config) -> Result<()> {
    log::write(paths, "Removing Rewind");
    return_files(paths, &config)?;
    let bcd = bcd();
    bcd.restore(&config.default, &config.original)?;
    bcd.set_timeout(config.timeout)?;
    registry::start_tray(None)?;
    if config.hibernate {
        native("powercfg.exe", &["/hibernate", "on"])?;
    }
    if let Some(id) = config.snapshot.take() {
        // Fails when Windows already cleaned it up.
        let _ = remove_snapshot(&id);
        save_config(paths.root(), &config)?;
    }
    remove_files(paths)
}

/// Puts the files of frozen drives back first. Stops if anything is left in a virtual disk.
fn return_files(paths: &Paths, config: &Config) -> Result<()> {
    if paths.state().exists() {
        println!("Putting the files of frozen drives back. This can take a while...");
        let mut win = Win::for_setup(Paths::new(paths.root()), config.clone());
        let outcome = engine::return_places(&mut win)
            .context("The files of a frozen drive are not back yet, so Rewind stays")?;
        if !outcome.ok {
            bail!("{} Rewind stays.", outcome.message);
        }
    }
    if let Some(folder) = places::leftovers().first() {
        bail!(
            "{} can hold files of yours, and Rewind has no record of them. Rewind stays. Nothing in that folder was changed.",
            folder.display()
        );
    }
    Ok(())
}

pub fn remove_snapshot(id: &str) -> Result<()> {
    powershell(&format!(
        "Get-CimInstance Win32_ShadowCopy -Filter \"ID='{id}'\" | Remove-CimInstance"
    ))
    .map(drop)
}

fn remove_files(paths: &Paths) -> Result<()> {
    let root = paths.root();
    // A setup that was stopped can leave the registry of the copy loaded, which keeps its disk busy.
    for hive in super::setup::HIVES {
        let _ = native("reg.exe", &["unload", &format!(r"HKLM\{hive}")]);
    }
    if files::delete(&paths.layer(0)).is_err() {
        vhd::detach(&paths.layer(0), root)?;
        files::delete(&paths.layer(0))?;
    }
    // Before the password goes, so that repeating an interrupted uninstall does not ask for it.
    files::delete(&paths.state())?;
    // Only a link. This removes the link and not what it shows.
    let link = root.join("snapshot");
    if link.symlink_metadata().is_ok() {
        fs::remove_dir(&link).context("Could not remove the snapshot link")?;
    }
    for name in PROGRAMS {
        files::delete_program(&root.join(name))?;
    }
    // `remove_dir_all` below cannot delete the read-only ones.
    for file in fs::read_dir(paths.disks()).into_iter().flatten() {
        files::delete(&file?.path())?;
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name() == CONFIG {
            continue;
        }
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(&path)
                .with_context(|| format!("Could not delete {}", path.display()))?;
        } else {
            files::delete(&path)?;
        }
    }
    files::delete(&root.join(CONFIG))?;
    fs::remove_dir(root).with_context(|| format!("Could not delete {}", root.display()))?;
    files::flush_volume(root)
}
