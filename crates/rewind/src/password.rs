//! The owner password: how it is stored, and how wrong tries are slowed down. No Windows calls.

use crate::cli::{Command, PasswordAction};
use anyhow::{Result, anyhow, bail};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{self, PasswordHasher, PasswordVerifier};
use rewind_core::types::Booted;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::Read;
use zeroize::Zeroizing;

/// A password in memory. Overwritten when it is no longer needed.
pub type Secret = Zeroizing<String>;

/// What the owner gave with a command. Never printed, so it has no `Debug`.
pub struct Passwords {
    pub current: Option<Secret>,
    pub new: Option<Secret>,
}

const SHORTEST: usize = 6;
/// In bytes.
pub const LONGEST: usize = 512;
const FREE_TRIES: u32 = 5;
const FIRST_WAIT: u64 = 30;
const LONGEST_WAIT: u64 = 15 * 60;

/// Saved where only administrators and SYSTEM can read it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Argon2id with its settings and random salt, as `$argon2id$v=19$...`.
    hash: String,
    /// Counted apart, so that a customer who guesses through the pipe cannot make the owner wait.
    /// Flattened because older files have only one count, which mostly came from customers.
    #[serde(flatten)]
    pipe: Tries,
    #[serde(default)]
    admin: Tries,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Tries {
    /// Wrong tries in a row.
    failed: u32,
    /// Seconds since 1970 of the last try.
    last_try: u64,
}

impl Record {
    pub fn new(password: &str) -> Result<Record> {
        check_new(password)?;
        let hash = Argon2::default()
            .hash_password(password.as_bytes())
            .map_err(|e| anyhow!("Could not protect the password: {e}"))?;
        Ok(Record {
            hash: hash.to_string(),
            pipe: Tries::default(),
            admin: Tries::default(),
        })
    }

    /// Checks a password. The try is saved as a wrong one first, so cutting the power
    /// while it is being checked does not give a free try.
    pub fn unlock(
        &mut self,
        password: &str,
        caller: Caller,
        now: u64,
        mut save: impl FnMut(&Record) -> Result<()>,
    ) -> Result<()> {
        let tries = self.tries(caller);
        let (before, wait) = (*tries, tries.start(now));
        if *tries != before {
            save(self)?;
        }
        if wait > 0 {
            bail!("Too many wrong passwords. Wait {wait} seconds, then try again.");
        }
        if !self.matches(password)? {
            match wait_after(self.tries(caller).failed) {
                0 => bail!("Wrong password."),
                wait => bail!("Wrong password. Wait {wait} seconds, then try again."),
            }
        }
        self.tries(caller).failed = 0;
        save(self)
    }

    fn tries(&mut self, caller: Caller) -> &mut Tries {
        match caller {
            Caller::Admin => &mut self.admin,
            Caller::Pipe => &mut self.pipe,
        }
    }

    fn matches(&self, password: &str) -> Result<bool> {
        let damaged = |e: String| anyhow!("The saved password is damaged: {e}");
        let hash = PasswordHash::new(&self.hash).map_err(|e| damaged(e.to_string()))?;
        match Argon2::default().verify_password(password.as_bytes(), &hash) {
            Ok(()) => Ok(true),
            Err(password_hash::Error::PasswordInvalid) => Ok(false),
            Err(e) => Err(damaged(e.to_string())),
        }
    }
}

impl Tries {
    /// Counts a try, or returns the seconds until one is allowed.
    fn start(&mut self, now: u64) -> u64 {
        // The clock was set back. The wait starts again, or it could last for years.
        self.last_try = self.last_try.min(now);
        let wait = (self.last_try + wait_after(self.failed)).saturating_sub(now);
        if wait == 0 {
            self.failed = self.failed.saturating_add(1);
            self.last_try = now;
        }
        wait
    }
}

/// Seconds to wait after this many wrong tries in a row.
fn wait_after(failed: u32) -> u64 {
    match failed.checked_sub(FREE_TRIES) {
        None => 0,
        Some(more) => (FIRST_WAIT << more.min(10)).min(LONGEST_WAIT),
    }
}

pub fn check_new(password: &str) -> Result<()> {
    if password.chars().count() < SHORTEST {
        bail!("The new password needs at least {SHORTEST} characters.");
    }
    if password.len() > LONGEST {
        bail!("The new password is too long.");
    }
    Ok(())
}

/// Who wants a command done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// `rewind.exe` itself runs as administrator.
    Admin,
    /// Anyone at the PC, through the service.
    Pipe,
}

/// Whether a command must be given the current password before it does anything. `has_menu` is
/// whether the boot menu shows the original Windows, which then has a password of its own.
pub fn is_needed(command: &Command, caller: Caller, has_menu: bool) -> bool {
    match command {
        Command::Status | Command::Service | Command::Accounts => false,
        // Anyone who may use the original Windows can restart it.
        Command::Restart => false,
        // There is none yet. Setup asks for a new one.
        Command::Setup { .. } => false,
        // For a forgotten password. Limited by `check_reset` instead.
        Command::Password(PasswordAction::Reset) => false,
        // An interrupted start shows the same menu, and the original Windows asks for its own.
        Command::Menu => false,
        // The way to `password reset` for a forgotten password. With a menu, that is the way.
        Command::Original => caller == Caller::Pipe || has_menu,
        _ => true,
    }
}

/// Whether a command sets a new password.
pub fn is_new_needed(command: &Command) -> bool {
    matches!(
        command,
        Command::Setup { .. }
            | Command::Password(PasswordAction::Change)
            | Command::Password(PasswordAction::Reset)
    )
}

pub fn check_reset(booted: Booted) -> Result<()> {
    if booted != Booted::Original {
        bail!("A forgotten password can only be reset from the original Windows.");
    }
    Ok(())
}

/// A password is needed and there is none. `rewind-ui.exe` knows it by the exit code.
#[derive(Debug)]
pub struct NotGiven;

impl std::error::Error for NotGiven {}

impl fmt::Display for NotGiven {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("No password was given.")
    }
}

/// Reads one password per line. Used for `--password-stdin`.
pub fn read_lines<const N: usize>(input: impl Read) -> Result<[Secret; N]> {
    let lines = read_optional_lines(input)?;
    if lines.iter().any(|line| line.is_empty()) {
        bail!(NotGiven);
    }
    Ok(lines)
}

/// The same, but any of them can be missing, and is empty then.
pub fn read_optional_lines<const N: usize>(mut input: impl Read) -> Result<[Secret; N]> {
    const LIMIT: usize = 4096;
    let mut bytes = Zeroizing::new([0u8; LIMIT]);
    let mut count = 0;
    while count < LIMIT && bytes[..count].iter().filter(|&&b| b == b'\n').count() < N {
        match input.read(&mut bytes[count..])? {
            0 => break,
            more => count += more,
        }
    }
    let Ok(text) = std::str::from_utf8(&bytes[..count]) else {
        bail!("The password could not be read. It must be UTF-8 text.");
    };
    // Some programs start their output with a byte order mark.
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let mut out = std::array::from_fn(|_| Secret::default());
    for line in &mut out {
        *line = Zeroizing::new(lines.next().unwrap_or_default().to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewind_core::types::Session;

    const GOOD: &str = "correct horse";

    fn fail(record: &mut Record, now: u64) -> String {
        let error = record
            .unlock("wrong one", Caller::Pipe, now, |_| Ok(()))
            .unwrap_err();
        error.to_string()
    }

    #[test]
    fn wait_times() {
        let waits: Vec<u64> = (0..12).map(wait_after).collect();
        assert_eq!(waits, [0, 0, 0, 0, 0, 30, 60, 120, 240, 480, 900, 900]);
        assert_eq!(wait_after(u32::MAX), 900);
    }

    #[test]
    fn stored_as_argon2id_with_a_new_salt_each_time() {
        let record = Record::new(GOOD).unwrap();
        assert!(
            record.hash.starts_with("$argon2id$v=19$m="),
            "{}",
            record.hash
        );
        assert_ne!(record.hash, Record::new(GOOD).unwrap().hash);
        let json = serde_json::to_string(&record).unwrap();
        assert!(!json.contains(GOOD));
        assert!(serde_json::from_str::<Record>(&json).unwrap() == record);
    }

    #[test]
    fn right_and_wrong() {
        let mut record = Record::new(GOOD).unwrap();
        assert_eq!(fail(&mut record, 100), "Wrong password.");
        assert_eq!(record.pipe.failed, 1);
        record.unlock(GOOD, Caller::Pipe, 100, |_| Ok(())).unwrap();
        assert_eq!(record.pipe.failed, 0);
    }

    #[test]
    fn five_wrong_tries_start_the_wait_even_for_the_right_password() {
        let mut record = Record::new(GOOD).unwrap();
        for _ in 0..4 {
            assert_eq!(fail(&mut record, 100), "Wrong password.");
        }
        assert!(fail(&mut record, 100).contains("Wait 30 seconds"));
        let error = record
            .unlock(GOOD, Caller::Pipe, 129, |_| Ok(()))
            .unwrap_err();
        assert!(error.to_string().contains("Wait 1 seconds"));
        assert_eq!(record.pipe.failed, 5);
        assert!(fail(&mut record, 130).contains("Wait 60 seconds"));
        record.unlock(GOOD, Caller::Pipe, 190, |_| Ok(())).unwrap();
        assert_eq!(record.pipe.failed, 0);
    }

    #[test]
    fn wrong_tries_on_one_side_never_make_the_other_wait() {
        for (guesser, other) in [(Caller::Pipe, Caller::Admin), (Caller::Admin, Caller::Pipe)] {
            let mut record = Record::new(GOOD).unwrap();
            let mut now = 100;
            for _ in 0..12 {
                let _ = record.unlock("wrong one", guesser, now, |_| Ok(()));
                now += LONGEST_WAIT;
            }
            now -= LONGEST_WAIT;
            // Also after a restart, which reads the counts from the file.
            let json = serde_json::to_string(&record).unwrap();
            let mut record: Record = serde_json::from_str(&json).unwrap();
            assert_eq!(*record.tries(other), Tries::default());
            let error = record.unlock("wrong one", other, now, |_| Ok(()));
            assert_eq!(error.unwrap_err().to_string(), "Wrong password.");
            record.unlock(GOOD, other, now, |_| Ok(())).unwrap();
            // The right password on one side gives no free tries on the other.
            let error = record.unlock(GOOD, guesser, now, |_| Ok(())).unwrap_err();
            assert!(error.to_string().contains("Wait 900 seconds"), "{error}");
        }
    }

    #[test]
    fn a_file_with_one_count_still_loads() {
        let hash = Record::new(GOOD).unwrap().hash;
        let old = format!(r#"{{"hash":"{hash}","failed":7,"last_try":1000}}"#);
        let mut record: Record = serde_json::from_str(&old).unwrap();
        assert_eq!((record.pipe.failed, record.pipe.last_try), (7, 1000));
        assert_eq!(record.admin, Tries::default());
        assert!(record.unlock(GOOD, Caller::Pipe, 1001, |_| Ok(())).is_err());
        record
            .unlock(GOOD, Caller::Admin, 1001, |_| Ok(()))
            .unwrap();
    }

    #[test]
    fn a_try_is_saved_before_it_is_checked() {
        let mut record = Record::new(GOOD).unwrap();
        let mut saved = Vec::new();
        record
            .unlock(GOOD, Caller::Pipe, 100, |r| {
                saved.push(r.pipe.failed);
                Ok(())
            })
            .unwrap();
        assert_eq!(saved, [1, 0]);
        // If it cannot be saved, it is not checked at all.
        let error = record.unlock(GOOD, Caller::Pipe, 100, |_| bail!("disk full"));
        assert_eq!(error.unwrap_err().to_string(), "disk full");
    }

    #[test]
    fn a_clock_set_back_restarts_the_wait() {
        let mut record = Record::new(GOOD).unwrap();
        record.pipe = Tries {
            failed: 5,
            last_try: 1_000_000,
        };
        let mut saves = 0;
        let mut count = |_: &Record| {
            saves += 1;
            Ok(())
        };
        assert!(record.unlock(GOOD, Caller::Pipe, 500, &mut count).is_err());
        assert_eq!(
            (record.pipe.failed, record.pipe.last_try, saves),
            (5, 500, 1)
        );
        record.unlock(GOOD, Caller::Pipe, 530, |_| Ok(())).unwrap();
    }

    const HOUR: i64 = 3600;
    /// Because of an empty battery on the board, or because a customer sets the clock.
    const CLOCK_CHANGES: [i64; 6] = [
        -HOUR,
        -7 * HOUR,
        -10 * 365 * 24 * HOUR,
        HOUR,
        7 * HOUR,
        10 * 365 * 24 * HOUR,
    ];
    const LAST: u64 = 1_800_000_000;

    #[test]
    fn a_clock_change_never_locks_the_owner_out() {
        for step in CLOCK_CHANGES {
            for failed in (0..=6).chain([100, u32::MAX]) {
                let now = LAST.checked_add_signed(step).unwrap();
                let mut tries = Tries {
                    failed,
                    last_try: LAST,
                };
                let wait = tries.start(now);
                let expected = if step < 0 { wait_after(failed) } else { 0 };
                assert_eq!(wait, expected, "{failed} wrong, {step} s");
                assert!(wait <= LONGEST_WAIT && tries.last_try <= now);
                if wait > 0 {
                    assert_eq!(tries.start(now + wait), 0);
                }
            }
        }
    }

    /// Setting it forward looks like the time that has passed, so it gives the one try that comes
    /// after every wait, and never more.
    #[test]
    fn a_clock_change_gives_no_free_tries() {
        for step in CLOCK_CHANGES {
            for failed in 0..=6 {
                let now = LAST.checked_add_signed(step).unwrap();
                let mut tries = Tries {
                    failed,
                    last_try: LAST,
                };
                let tried = (0..20).filter(|_| tries.start(now) == 0).count() as u32;
                let after_wait = u32::from(step > 0);
                let allowed = FREE_TRIES.saturating_sub(failed).max(after_wait);
                assert_eq!(tried, allowed, "{failed} wrong, {step} s");
                assert_eq!(tries.failed, failed + tried);
            }
        }
    }

    /// Files from before the two sides were counted apart, and new ones, with the real password.
    #[test]
    fn the_right_password_works_after_a_clock_change() {
        let hash = Record::new(GOOD).unwrap().hash;
        for failed in [0, 4, 6] {
            let count = format!(r#""failed":{failed},"last_try":{LAST}"#);
            let old = format!(r#"{{"hash":"{hash}",{count}}}"#);
            let new = format!(r#"{{"hash":"{hash}",{count},"admin":{{{count}}}}}"#);
            for (file, caller) in [
                (&old, Caller::Pipe),
                (&old, Caller::Admin),
                (&new, Caller::Admin),
            ] {
                let mut record: Record = serde_json::from_str(file).unwrap();
                let now = LAST - 7 * HOUR as u64;
                let mut first = || record.unlock(GOOD, caller, now, |_| Ok(()));
                if let Err(e) = first() {
                    assert!(failed == 6 && e.to_string().contains("Wait 60 seconds"));
                    record.unlock(GOOD, caller, now + 60, |_| Ok(())).unwrap();
                }
            }
        }
    }

    #[test]
    fn a_damaged_record_never_unlocks() {
        let mut record = Record::new(GOOD).unwrap();
        record.hash = "nonsense".into();
        let error = record
            .unlock(GOOD, Caller::Pipe, 0, |_| Ok(()))
            .unwrap_err();
        assert!(error.to_string().contains("damaged"));
    }

    #[test]
    fn short_passwords_are_refused() {
        assert!(Record::new("12345").is_err());
        assert!(check_new("123456").is_ok());
        assert!(check_new(&"x".repeat(LONGEST + 1)).is_err());
        assert!(check_new("\u{f1}\u{f1}\u{f1}").is_err());
    }

    #[test]
    fn everything_that_changes_something_needs_the_password() {
        use PasswordAction::{Change, Check, Reset};
        for command in [
            Command::Thaw,
            Command::Freeze,
            Command::Discard,
            Command::Rollback,
            Command::Repair,
            Command::Uninstall { yes: true },
            Command::Password(Check),
            Command::Password(Change),
        ] {
            assert!(is_needed(&command, Caller::Admin, false), "{command:?}");
            assert!(is_needed(&command, Caller::Pipe, false), "{command:?}");
        }
        for command in [
            Command::Status,
            Command::Service,
            Command::Menu,
            Command::Password(Reset),
        ] {
            assert!(!is_needed(&command, Caller::Admin, true), "{command:?}");
        }
    }

    #[test]
    fn a_forgotten_password_always_leaves_a_way_to_the_original_windows() {
        assert!(!is_needed(&Command::Original, Caller::Admin, false));
        // Here the way is the menu.
        assert!(is_needed(&Command::Original, Caller::Admin, true));
        assert!(is_needed(&Command::Original, Caller::Pipe, false));
    }

    #[test]
    fn reset_only_from_the_original_windows() {
        assert!(check_reset(Booted::Original).is_ok());
        assert!(check_reset(Booted::Session(Session::A)).is_err());
        assert!(check_reset(Booted::Layer(1)).is_err());
    }

    #[test]
    fn reading_lines() {
        let read =
            |text: &str| read_lines::<2>(text.as_bytes()).map(|lines| lines.map(|l| l.to_string()));
        assert_eq!(
            read("old one\r\nnew one\r\n").unwrap(),
            ["old one", "new one"]
        );
        assert_eq!(read("\u{feff} a \nb").unwrap(), [" a ", "b"]);
        assert!(read("only one\n").is_err());
        assert!(read("\n\n").is_err());
        assert!(read_lines::<1>(&b"\xff\xfe\n"[..]).is_err());
        let optional = |text: &str| {
            let lines = read_optional_lines::<3>(text.as_bytes()).unwrap();
            lines.map(|l| l.to_string())
        };
        assert_eq!(optional("one"), ["one", "", ""]);
        assert_eq!(optional("one\r\n\r\nthree\r\n"), ["one", "", "three"]);
        assert_eq!(optional(""), ["", "", ""]);
    }
}
