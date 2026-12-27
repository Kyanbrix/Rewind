//! Asks for the owner password and keeps its record on the real disk.

use super::{files, load_config, now, save_config};
use crate::accounts::{Answer, Given};
use crate::cli::Command;
use crate::password::{self, Caller, NotGiven, Passwords, Record, Secret};
use anyhow::{Context, Result, bail};
use std::fs::{self, File};
use std::os::windows::io::AsHandle;
use std::path::{Path, PathBuf};

/// Setup makes this folder readable for administrators and SYSTEM only.
pub const FOLDER: &str = "owner";

fn file(root: &Path) -> PathBuf {
    root.join(FOLDER).join("password.json")
}

pub fn exists(root: &Path) -> Result<bool> {
    Ok(file(root).try_exists()?)
}

/// Where passwords come from.
#[derive(Clone, Copy)]
pub struct Source {
    pub stdin: bool,
    /// Whether to ask on the console if `stdin` is off.
    pub console: bool,
}

impl Source {
    /// Gets what the command needs. Two passwords come on two lines, the current one first.
    /// `has_menu` is only looked at for `original`.
    pub fn ask(self, command: &Command, caller: Caller, has_menu: bool) -> Result<Passwords> {
        let current = password::is_needed(command, caller, has_menu);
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
        self.prompt("Owner password: ")
    }

    /// The Rewind password, and what setup asks for the original Windows.
    pub fn for_setup(self, answer: &Answer, check: Option<&str>) -> Result<(Secret, Given)> {
        let filled = |line: Secret| (!line.is_empty()).then_some(line);
        if self.stdin {
            let [rewind, new, current] = password::read_optional_lines(stdin()?)?;
            let given = Given {
                new: filled(new),
                current: check.map(|name| (name.into(), current)),
            };
            return Ok((filled(rewind).context(NotGiven)?, given));
        }
        let rewind = self.new_password()?;
        let new = if answer.ask_new {
            let names = answer.open.join(", ");
            println!(
                "These accounts of the original Windows get a password: {names}. Customers do not need it. Write it on paper."
            );
            Some(self.twice("New password for the original Windows: ")?)
        } else {
            None
        };
        let ask = |name: &str| self.prompt(&format!("Present Windows password of {name}: "));
        let current = check
            .filter(|_| !answer.ask_current.is_empty())
            .map(|name| anyhow::Ok((name.to_string(), ask(name)?)))
            .transpose()?;
        Ok((rewind, Given { new, current }))
    }

    /// The Rewind password if it is needed, and the one for the original Windows if it is known.
    pub fn for_uninstall(
        self,
        rewind: bool,
        original: bool,
    ) -> Result<(Passwords, Option<Secret>)> {
        let filled = |line: Secret| (!line.is_empty()).then_some(line);
        let (current, original) = if self.stdin {
            let [current, original] = password::read_optional_lines(stdin()?)?;
            (filled(current), filled(original))
        } else {
            let text = "Password for the original Windows (empty if you do not know it): ";
            (
                rewind.then(|| self.current()).transpose()?,
                original
                    .then(|| self.prompt(text))
                    .transpose()?
                    .and_then(filled),
            )
        };
        Ok((Passwords { current, new: None }, original))
    }

    pub fn new_password(self) -> Result<Secret> {
        if self.stdin {
            return self.current();
        }
        self.twice("New owner password: ")
    }

    fn twice(self, text: &str) -> Result<Secret> {
        let new = self.prompt(text)?;
        if new != self.prompt("The same password again: ")? {
            bail!("The two passwords are not the same. Nothing was changed.");
        }
        Ok(new)
    }

    fn prompt(self, text: &str) -> Result<Secret> {
        if !self.console {
            bail!(NotGiven);
        }
        rpassword::prompt_password(text).map(Secret::new).context(
            "Could not ask for the password. Use --password-stdin when there is no console",
        )
    }
}

/// The normal `Stdin` keeps a copy of what it read.
fn stdin() -> Result<File> {
    let handle = std::io::stdin().as_handle().try_clone_to_owned();
    Ok(handle.context("There is no standard input")?.into())
}

/// Refuses unless the owner password is given.
pub fn unlock(root: &Path, passwords: &Passwords, caller: Caller) -> Result<()> {
    let password = passwords.current.as_ref().context(NotGiven)?;
    let path = file(root);
    if !path.exists() {
        bail!(
            "The owner password is missing. Set a new one with \"password reset\" in the original Windows."
        );
    }
    let text = fs::read(&path).context("Could not read the saved password")?;
    let mut record: Record =
        serde_json::from_slice(&text).context("The saved password is damaged")?;
    let now = now()?;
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
