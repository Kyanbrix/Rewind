//! What goes through the pipe between a customer's account and the service. Anyone at the PC can
//! send anything here, so a request has one fixed size and shape, and everything else is refused.

use crate::cli::{Command, DriveAction, PasswordAction, Setting};
use crate::password::{self, Caller, LONGEST, Passwords, Secret};
use anyhow::{Context, Result, bail, ensure};
use rewind_core::status::Outcome;
use zeroize::Zeroizing;

/// Changes with every change of the format.
const MAGIC: &[u8; 4] = b"RWD2";
/// Format, command, restart, drive letter.
const HEADER: usize = MAGIC.len() + 3;
const FIELD: usize = 2 + LONGEST;
/// Header, current password, new password. Always this long, so the size tells nothing.
pub const REQUEST_SIZE: usize = HEADER + 2 * FIELD;
pub const ANSWER_LIMIT: usize = 16 * 1024;
/// Even if every character needs six bytes in JSON, this stays below the limit.
const LONGEST_MESSAGE: usize = 2000;

/// The only commands the service does for others.
const NUMBERS: std::ops::RangeInclusive<u8> = 1..=11;

/// `drive` is 0 or a letter from A to Z.
fn command(number: u8, drive: u8) -> Option<Command> {
    let set = |mode| {
        Command::Drives(DriveAction::Set {
            drive: drive.into(),
            mode,
        })
    };
    let command = match number {
        1 => Command::Password(PasswordAction::Check),
        2 => Command::Password(PasswordAction::Change),
        3 => Command::Thaw,
        4 => Command::Freeze,
        5 => Command::Discard,
        6 => Command::Rollback,
        7 => Command::Original,
        8 => set(Setting::Frozen),
        9 => set(Setting::Thawed),
        10 => Command::Drives(DriveAction::Clean {
            drive: drive.into(),
        }),
        11 => Command::Menu,
        _ => return None,
    };
    let valid = match command {
        Command::Drives(_) => drive.is_ascii_uppercase(),
        _ => drive == 0,
    };
    valid.then_some(command)
}

/// Number and drive of a command, as sent.
fn numbers(wanted: &Command) -> Option<(u8, u8)> {
    let drive = match wanted {
        Command::Drives(DriveAction::Set { drive, .. } | DriveAction::Clean { drive }) => {
            u8::try_from(*drive).ok()?
        }
        _ => 0,
    };
    NUMBERS
        .map(|number| (number, drive))
        .find(|(number, drive)| command(*number, *drive).as_ref() == Some(wanted))
}

pub struct Request {
    pub command: Command,
    pub restart: bool,
    pub passwords: Passwords,
}

pub fn is_accepted(command: &Command) -> bool {
    numbers(command).is_some()
}

pub fn encode(request: &Request) -> Result<Zeroizing<Vec<u8>>> {
    let (number, drive) =
        numbers(&request.command).context("The Rewind service does not do this")?;
    // Reserved in full, because growing would leave copies of the passwords behind.
    let mut out = Zeroizing::new(Vec::with_capacity(REQUEST_SIZE));
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&[number, request.restart.into(), drive]);
    for password in [&request.passwords.current, &request.passwords.new] {
        let bytes = password.as_ref().map_or(&[][..], |p| p.as_bytes());
        ensure!(bytes.len() <= LONGEST, "The password is too long.");
        out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(bytes);
        let end = out.len() + LONGEST - bytes.len();
        out.resize(end, 0);
    }
    Ok(out)
}

pub fn decode(bytes: &[u8]) -> Result<Request> {
    ensure!(bytes.len() == REQUEST_SIZE, "wrong size");
    let (header, fields) = bytes.split_at(HEADER);
    ensure!(header.starts_with(MAGIC), "unknown format");
    let command = command(header[4], header[6]).context("unknown command")?;
    let restart = match header[5] {
        0 => false,
        1 => true,
        _ => bail!("unknown option"),
    };
    let (current, new) = fields.split_at(FIELD);
    let passwords = Passwords {
        current: field(current)?,
        new: field(new)?,
    };
    let needed = password::is_needed(&command, Caller::Pipe, false);
    ensure!(passwords.current.is_some() || !needed, "missing password");
    ensure!(needed || passwords.current.is_none(), "unexpected password");
    ensure!(
        passwords.new.is_some() == password::is_new_needed(&command),
        "missing or unexpected new password"
    );
    Ok(Request {
        command,
        restart,
        passwords,
    })
}

fn field(bytes: &[u8]) -> Result<Option<Secret>> {
    let (length, rest) = bytes.split_at(2);
    let length = usize::from(u16::from_le_bytes([length[0], length[1]]));
    ensure!(length <= rest.len(), "wrong length");
    let (text, padding) = rest.split_at(length);
    ensure!(padding.iter().all(|&b| b == 0), "unexpected data");
    let text = std::str::from_utf8(text).context("not text")?;
    Ok((!text.is_empty()).then(|| Secret::new(text.to_string())))
}

pub fn encode_answer(outcome: &Outcome) -> Vec<u8> {
    let short = Outcome {
        message: outcome.message.chars().take(LONGEST_MESSAGE).collect(),
        ..outcome.clone()
    };
    serde_json::to_vec(&short).expect("an outcome is always valid JSON")
}

pub fn decode_answer(bytes: &[u8]) -> Result<Outcome> {
    serde_json::from_slice(bytes).context("The answer of the Rewind service was not understood")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Option<Secret> {
        Some(Secret::new(text.to_string()))
    }

    fn bytes(command: Command, current: Option<Secret>, new: Option<Secret>) -> Vec<u8> {
        let request = Request {
            command,
            restart: true,
            passwords: Passwords { current, new },
        };
        encode(&request).unwrap().to_vec()
    }

    fn all() -> impl Iterator<Item = Command> {
        NUMBERS.map(|n| command(n, 0).or_else(|| command(n, b'D')).unwrap())
    }

    fn thaw() -> Vec<u8> {
        bytes(Command::Thaw, secret("p\u{e4}ssword"), None)
    }

    fn error(bytes: &[u8]) -> String {
        match decode(bytes) {
            Ok(_) => panic!("this must be refused"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn every_command_arrives_as_it_was_sent() {
        for command in all() {
            let new = password::is_new_needed(&command).then(|| secret("new one").unwrap());
            let needed = password::is_needed(&command, Caller::Pipe, false);
            let current = secret("p\u{e4}ssword").filter(|_| needed);
            let sent = bytes(command.clone(), current, new);
            assert_eq!(sent.len(), REQUEST_SIZE);
            let got = decode(&sent).unwrap();
            assert_eq!(got.command, command);
            assert!(got.restart);
            let current = got.passwords.current.map(|p| p.to_string());
            assert_eq!(current.as_deref(), needed.then_some("p\u{e4}ssword"));
            assert_eq!(
                got.passwords.new.is_some(),
                password::is_new_needed(&command)
            );
        }
    }

    #[test]
    fn only_the_menu_needs_no_password() {
        let menu = decode(&bytes(Command::Menu, None, None)).unwrap();
        assert_eq!(menu.command, Command::Menu);
        for command in all().filter(|command| *command != Command::Menu) {
            assert!(
                password::is_needed(&command, Caller::Pipe, false),
                "{command:?}"
            );
            // Refused while reading the message, before anything looks at who sent it.
            let new = password::is_new_needed(&command).then(|| secret("new one").unwrap());
            assert_eq!(error(&bytes(command, None, new)), "missing password");
        }
    }

    #[test]
    fn dangerous_commands_are_not_sent() {
        for command in [
            Command::Setup {
                size_gb: 64,
                keep_outside: vec![],
                freeze_drive: vec![],
                check_account: None,
                yes: true,
            },
            Command::Uninstall { yes: true },
            Command::Accounts,
            Command::Restart,
            Command::Repair,
            Command::Status,
            Command::Service,
            Command::Password(PasswordAction::Reset),
            Command::Drives(DriveAction::Clean { drive: 'd' }),
            Command::Drives(DriveAction::Clean { drive: '\u{144}' }),
        ] {
            assert!(!is_accepted(&command), "{command:?}");
            let request = Request {
                command,
                restart: false,
                passwords: Passwords {
                    current: secret("password"),
                    new: None,
                },
            };
            assert!(encode(&request).is_err());
        }
    }

    #[test]
    fn wrong_sizes_are_refused() {
        let good = thaw();
        for size in [0, 1, 4, HEADER, REQUEST_SIZE - 1] {
            assert_eq!(error(&good[..size]), "wrong size");
        }
        assert_eq!(error(&[&good[..], &[0]].concat()), "wrong size");
        assert_eq!(error(&vec![0; 1 << 20]), "wrong size");
    }

    #[test]
    fn garbage_is_refused() {
        assert_eq!(error(&[0xff; REQUEST_SIZE]), "unknown format");
        for first in 0..=255u8 {
            // Any byte pattern behind a right start must be refused without a panic.
            let mut noise = [first; REQUEST_SIZE];
            noise[..4].copy_from_slice(MAGIC);
            assert!(decode(&noise).is_err());
            (noise[4], noise[5], noise[6]) = (3, 0, 0);
            assert!(decode(&noise).is_err());
        }
    }

    #[test]
    fn one_changed_byte_is_refused() {
        let change = |at: usize, value: u8| {
            let mut sent = thaw();
            sent[at] = value;
            error(&sent)
        };
        assert_eq!(change(3, b'1'), "unknown format");
        for number in [0, 8, 9, 10, 12, 255] {
            assert_eq!(change(4, number), "unknown command");
        }
        // The menu takes no password.
        assert_eq!(change(4, 11), "unexpected password");
        assert_eq!(change(5, 2), "unknown option");
        // Only the commands for drives take a drive.
        assert_eq!(change(6, b'D'), "unknown command");
        assert_eq!(change(HEADER + 1, 0xff), "wrong length");
        assert_eq!(change(HEADER + 2, 0xff), "not text");
        assert_eq!(change(HEADER + FIELD - 1, 1), "unexpected data");
        assert_eq!(change(REQUEST_SIZE - 1, 1), "unexpected data");
    }

    #[test]
    fn a_drive_is_one_capital_letter() {
        let clean = Command::Drives(DriveAction::Clean { drive: 'D' });
        let good = bytes(clean, secret("password"), None);
        for value in 0..=255u8 {
            let mut sent = good.clone();
            sent[6] = value;
            assert_eq!(decode(&sent).is_ok(), value.is_ascii_uppercase(), "{value}");
        }
    }

    #[test]
    fn missing_passwords_are_refused() {
        use PasswordAction::{Change, Check};
        assert_eq!(error(&bytes(Command::Thaw, None, None)), "missing password");
        let new = "missing or unexpected new password";
        let change = Command::Password(Change);
        assert_eq!(error(&bytes(change.clone(), secret("old one"), None)), new);
        assert_eq!(
            error(&bytes(change, None, secret("new one"))),
            "missing password"
        );
        let check = Command::Password(Check);
        assert_eq!(
            error(&bytes(check, secret("old one"), secret("new one"))),
            new
        );
    }

    #[test]
    fn the_longest_password_fits_and_a_longer_one_is_refused() {
        let longest = "x".repeat(LONGEST);
        let got = decode(&bytes(Command::Thaw, secret(&longest), None)).unwrap();
        assert_eq!(got.passwords.current.unwrap().len(), LONGEST);
        let request = Request {
            command: Command::Thaw,
            restart: true,
            passwords: Passwords {
                current: secret(&(longest + "x")),
                new: None,
            },
        };
        assert!(encode(&request).is_err());
    }

    #[test]
    fn answers() {
        let outcome = Outcome {
            ok: true,
            message: "\u{1}".repeat(100_000),
            will_restart: true,
        };
        let sent = encode_answer(&outcome);
        assert!(sent.len() <= ANSWER_LIMIT, "{}", sent.len());
        let got = decode_answer(&sent).unwrap();
        assert!(got.ok && got.will_restart);
        assert!(decode_answer(b"").is_err());
        assert!(decode_answer(b"{\"ok\":true").is_err());
    }
}
