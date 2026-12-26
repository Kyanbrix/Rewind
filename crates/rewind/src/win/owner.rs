//! Asks for the owner password and keeps its record on the real disk.

use super::{files, load_config, save_config};
use crate::cli::Command;
use crate::password::{self, Caller, Passwords, Record, Secret};
use anyhow::{Context, Result, bail};
use std::fs::{self, File};
use std::os::windows::io::AsHandle;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Setup makes this folder readable for administrators and SYSTEM only.
pub const FOLDER: &str = "owner";

fn file(root: &Path) -> PathBuf {
    root.join(FOLDER).join("password.json")
}

pub fn exists(root: &Path) -> bool {
    file(root).exists()
}

/// Where passwords come from.
#[derive(Clone, Copy)]
pub struct Source {
    pub stdin: bool,
}

impl Source {
    /// Gets what the command needs. Two passwords come on two lines, the current one first.
    pub fn ask(self, command: &Command, caller: Caller) -> Result<Passwords> {
        let current = password::is_needed(command, caller);
        let new = password::is_new_needed(command);
        if current && new && self.stdin {
            let [current, new] = password::read_lines(stdin()?)?;
            return Ok(Passwords {
                current: Some(current),
                new: Some(new),
            });
        }
        Ok(Passwords {
            current: current.then(|| self.current()).transpose()?,
            new: new.then(|| self.new_password()).transpose()?,
        })
    }

    fn current(self) -> Result<Secret> {
        if self.stdin {
            let [password] = password::read_lines(stdin()?)?;
            return Ok(password);
        }
        prompt("Owner password: ")
    }

    pub fn new_password(self) -> Result<Secret> {
        if self.stdin {
            return self.current();
        }
        let new = prompt("New owner password: ")?;
        if new != prompt("The same password again: ")? {
            bail!("The two passwords are not the same. Nothing was changed.");
        }
        Ok(new)
    }
}

/// The normal `Stdin` keeps a copy of what it read.
fn stdin() -> Result<File> {
    let handle = std::io::stdin().as_handle().try_clone_to_owned();
    Ok(handle.context("There is no standard input")?.into())
}

fn prompt(text: &str) -> Result<Secret> {
    rpassword::prompt_password(text)
        .map(Secret::new)
        .context("Could not ask for the password. Use --password-stdin when there is no console")
}

/// Refuses unless the owner password is given.
pub fn unlock(root: &Path, passwords: &Passwords, caller: Caller) -> Result<()> {
    let password = passwords
        .current
        .as_ref()
        .context("No password was given.")?;
    let path = file(root);
    if !path.exists() {
        bail!(
            "The owner password is missing. Set a new one with \"password reset\" in the original Windows."
        );
    }
    let text = fs::read(&path).context("Could not read the saved password")?;
    let mut record: Record =
        serde_json::from_slice(&text).context("The saved password is damaged")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    record.unlock(password, caller, now, |record| save(root, record))
}

pub fn set_new(root: &Path, passwords: &Passwords) -> Result<()> {
    let password = passwords
        .new
        .as_ref()
        .context("No new password was given.")?;
    set(root, &Record::new(password)?)
}

/// Replaces the password without asking for the old one.
pub fn set(root: &Path, record: &Record) -> Result<()> {
    save(root, record)?;
    // Standard users can read the config but not the record, and `status` must work for them.
    let mut config = load_config(root)?;
    if !config.password_set {
        config.password_set = true;
        save_config(root, &config)?;
    }
    Ok(())
}

fn save(root: &Path, record: &Record) -> Result<()> {
    // Only missing if someone deleted it. A new one is as private, because of the rights on `root`.
    fs::create_dir_all(root.join(FOLDER))?;
    files::write_safely(&file(root), &serde_json::to_vec(record)?)
        .context("Could not save the password record")
}
