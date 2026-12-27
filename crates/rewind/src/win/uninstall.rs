use super::owner::{self, Source};
use super::platform::Win;
use super::{
    accounts, bcd, bcd_of, done, files, load_config, log, native, places, powershell, registry,
    save_config, say, system_drive, vhd,
};
use crate::accounts as account_rules;
use crate::checks::Traces;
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
        let traces = Traces {
            password: owner::exists(paths.root())?,
            state: paths.state().try_exists()?,
            setup_done: config.setup_done,
            boot_entries: bcd().has_ours()?,
            moved_files: !places::leftovers()?.is_empty(),
        };
        let need_password = traces.need_password();
        let changed = config.accounts.as_ref().map_or(&[][..], |a| &a.changed);
        let mut original = None;
        if need_password || !changed.is_empty() {
            let (passwords, known) = source.for_uninstall(need_password, !changed.is_empty())?;
            if need_password {
                owner::unlock(paths.root(), &passwords, Caller::Admin)?;
            }
            original = known;
        }
        if let Some(password) = &original {
            account_rules::check_known(&accounts::Local, changed, password)?;
        }
        let keep = undo(&paths, config, original.as_ref().map(|p| p.as_str()))?;
        return Ok(done(&format!(
            "Rewind is removed. The PC starts the original Windows as before.{}",
            account_rules::kept(&keep)
        )));
    }
    // Setup writes its config before it changes anything else, so there is nothing to put back.
    if paths.layer(0).exists() || paths.state().try_exists()? || owner::exists(paths.root())? {
        bail!(
            "{CONFIG} is missing from {}, so the old settings are unknown. Nothing was changed.",
            paths.root().display()
        );
    }
    remove_files(&paths)?;
    Ok(done("Removed an unfinished setup."))
}

/// Puts everything back. Can be repeated after a power cut, because the config is removed last.
/// Returns the accounts of the original Windows that keep a password.
pub fn undo(paths: &Paths, mut config: Config, original: Option<&str>) -> Result<Vec<String>> {
    log::start(paths);
    log::write(paths, "Removing Rewind");
    return_files(paths, &config)?;
    let bcd = bcd_of(&config);
    bcd.restore(&config.default, &config.original)?;
    if let Some(menu) = &config.menu {
        bcd.restore_menu(menu, &config.original)?;
    }
    bcd.set_timeout(config.timeout)?;
    // After the PC starts this Windows again, and before Rewind forgets what it was.
    let keep = match &config.accounts {
        Some(accounts) => accounts::release(&accounts.changed, &accounts.screen, original)?,
        None => vec![],
    };
    registry::start_tray(None)?;
    if config.hibernate {
        native("powercfg.exe", &["/hibernate", "on"])?;
    }
    if let Some(id) = config.snapshot.take() {
        // Fails when Windows already cleaned it up.
        let _ = remove_snapshot(&id);
        save_config(paths.root(), &config)?;
    }
    remove_files(paths)?;
    registry::forget_notes()?;
    Ok(keep)
}

/// Puts the files of frozen drives back first. Stops if anything is left in a virtual disk.
fn return_files(paths: &Paths, config: &Config) -> Result<()> {
    if paths.state().exists() {
        say("Putting the files of frozen drives back. This can take a while...");
        let mut win = Win::for_setup(Paths::new(paths.root()), config.clone());
        let outcome = engine::return_places(&mut win)
            .context("The files of a frozen drive are not back yet, so Rewind stays")?;
        if !outcome.ok {
            bail!("{} Rewind stays.", outcome.message);
        }
    }
    if let Some(folder) = places::leftovers()?.first() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::{output_of, system_command};
    use std::os::windows::process::CommandExt;

    /// Setup leaves the games outside, and the copied Windows reaches them through a junction.
    /// Needs administrator rights.
    #[test]
    fn games_stay_when_an_unfinished_setup_is_removed() {
        let place = std::env::temp_dir().join(format!("rewind-remove-{}", std::process::id()));
        let (games, paths) = (place.join("Games"), Paths::new(place.join(FOLDER)));
        fs::create_dir_all(&games).unwrap();
        fs::write(games.join("save.dat"), "mine").unwrap();
        for folder in [paths.disks(), paths.root().join(owner::FOLDER)] {
            fs::create_dir_all(folder).unwrap();
        }
        // As the crash on Windows 10 left them, but with a finished disk that is read-only.
        for file in ["new-template-0.vhdx", "layer-0.vhdx"] {
            fs::write(paths.disks().join(file), []).unwrap();
        }
        files::set_read_only(&paths.layer(0), true).unwrap();
        for file in [CONFIG, "rewind.log", "bcd-backup", "rewind.exe"] {
            fs::write(paths.root().join(file), "x").unwrap();
        }
        for link in ["snapshot", r"owner\Games"] {
            let mut command = system_command("cmd.exe");
            command.raw_arg(format!(
                "/c mklink /j \"{}\" \"{}\"",
                paths.root().join(link).display(),
                games.display()
            ));
            output_of(command, "mklink").unwrap();
        }
        assert!(paths.root().join(r"owner\Games\save.dat").exists());

        remove_files(&paths).unwrap();
        assert!(!paths.root().exists());
        assert_eq!(fs::read_to_string(games.join("save.dat")).unwrap(), "mine");
        fs::remove_dir_all(&place).unwrap();
    }
}
