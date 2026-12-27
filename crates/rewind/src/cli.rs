use crate::checks::SMALLEST_DISK;
use clap::{Parser, Subcommand, ValueEnum};
use rewind_core::status::{Drive, DriveMode, Protection, Status};

#[derive(Parser, Debug)]
#[command(
    name = "rewind",
    version,
    about = "Brings this PC back to clean at every restart."
)]
pub struct Cli {
    /// Print the result as JSON
    #[arg(long, global = true)]
    pub json: bool,
    /// Do not restart the PC. Restart it yourself to finish
    #[arg(long, global = true)]
    pub no_restart: bool,
    /// Read the owner password from the first line of standard input
    #[arg(long, global = true)]
    pub password_stdin: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum Command {
    /// Show the current state
    Status,
    /// Copy this PC's Windows into Rewind
    Setup {
        /// Largest size the copied Windows can grow to
        #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(i64::from(SMALLEST_DISK)..=2000))]
        size_gb: u32,
        /// Folder on this drive that stays outside and is never reset, such as Games
        #[arg(long, value_name = "FOLDER")]
        keep_outside: Vec<String>,
        /// Another drive in this PC to freeze too, such as D
        #[arg(long, value_name = "DRIVE", value_parser = letter)]
        freeze_drive: Vec<char>,
        /// An administrator of this Windows, to check that you can sign in to it later. With
        /// --password-stdin: line 1 is the Rewind password, line 2 the new password for accounts
        /// without one, line 3 the present password of this administrator
        #[arg(long, value_name = "NAME")]
        check_account: Option<String>,
        /// Really do it. Without this, only the checks run
        #[arg(long)]
        yes: bool,
    },
    /// Keep changes from the next start
    Thaw,
    /// Lock changes in
    Freeze,
    /// Drop the current thawed changes
    Discard,
    /// Go back to the layer before
    Rollback,
    /// From the original Windows: rebuild sessions and boot entries
    Repair,
    /// Start the original Windows once, for repair or uninstall
    Original,
    /// Restart into the boot menu, which also has the original Windows. For a forgotten password
    Menu,
    /// Remove Rewind and restore the original boot settings
    Uninstall {
        /// Really do it
        #[arg(long)]
        yes: bool,
    },
    /// Show what setup needs to know about the accounts of this Windows, as JSON
    Accounts,
    /// Restart the original Windows into Rewind
    Restart,
    /// Check, change or reset the owner password
    #[command(subcommand)]
    Password(PasswordAction),
    /// Freeze other drives in this PC
    #[command(subcommand)]
    Drives(DriveAction),
    #[command(hide = true)]
    Service,
}

#[derive(Subcommand, Debug, Clone, Copy, PartialEq)]
pub enum DriveAction {
    /// Wipe a drive back at every restart, or always keep what is saved on it
    Set {
        #[arg(value_parser = letter)]
        drive: char,
        mode: Setting,
    },
    /// Delete the old files that are left on a drive after it was frozen
    Clean {
        #[arg(value_parser = letter)]
        drive: char,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq)]
pub enum Setting {
    Frozen,
    Thawed,
}

impl From<Setting> for DriveMode {
    fn from(setting: Setting) -> DriveMode {
        match setting {
            Setting::Frozen => DriveMode::Frozen,
            Setting::Thawed => DriveMode::AlwaysThawed,
        }
    }
}

pub const DRIVES: bool = cfg!(feature = "drives");
/// Passwords for the original Windows, and a menu after a start that failed. Only together, because
/// the menu lets anyone start the original Windows.
pub const WAY_OUT: bool = cfg!(feature = "way-out");

/// Refuses what this build cannot do safely yet.
pub fn check_ready(command: &Command) -> anyhow::Result<()> {
    let wants_drives = match command {
        Command::Drives(_) => true,
        Command::Setup { freeze_drive, .. } => !freeze_drive.is_empty(),
        _ => false,
    };
    if wants_drives && !DRIVES {
        anyhow::bail!(
            "This version of Rewind cannot freeze other drives yet. Nothing was changed."
        );
    }
    Ok(())
}

/// `D` or `D:`, never a path.
fn letter(text: &str) -> Result<char, String> {
    match text.strip_suffix(':').unwrap_or(text).as_bytes() {
        [c] if c.is_ascii_alphabetic() => Ok(c.to_ascii_uppercase() as char),
        _ => Err("a drive is one letter, such as D".into()),
    }
}

#[derive(Subcommand, Debug, Clone, Copy, PartialEq)]
pub enum PasswordAction {
    /// Say whether the password is right
    Check,
    /// With --password-stdin: the old password on line 1, the new one on line 2
    Change,
    /// Set a new password without the old one. Only from the original Windows
    Reset,
}

pub fn status_text(s: &Status) -> String {
    let state = match s.protection {
        Protection::NotInstalled => "Rewind is not set up on this PC",
        Protection::Frozen => "Frozen: the next restart is clean",
        Protection::Thawed => "Thawed: changes are being kept",
        Protection::Finishing => {
            "Finishing: this can take a few minutes, then the PC restarts by itself. Do not switch it off"
        }
        Protection::Original => "This is the original Windows, outside Rewind",
        Protection::Problem => "There is a problem",
    };
    let mut out = format!("{state}\n");
    if let Some(problem) = &s.problem {
        out += &format!("Problem:     {problem}\n");
    }
    if let Some(warning) = &s.warning {
        out += &format!("Warning:     {warning}\n");
    }
    if let Some(layer) = s.layer {
        out += &format!("Layer:       {layer} (of {})\n", s.layer_count);
    }
    if s.layer.is_some() && !s.password_set {
        out += "Password:    none\n";
    }
    out += &format!("Windows:     {}\n", s.windows);
    let secure_boot = match s.secure_boot {
        Some(true) => "on",
        Some(false) => "off",
        None => "unknown",
    };
    out += &format!(
        "Secure Boot: {secure_boot}\nFree space:  {} GB\n",
        s.free_gb
    );
    for drive in &s.drives {
        out += &drive_text(drive);
    }
    out
}

fn drive_text(d: &Drive) -> String {
    let word = |mode| match mode {
        DriveMode::Frozen => "frozen",
        DriveMode::AlwaysThawed => "always thawed",
    };
    let mut out = format!("Drive {}:    {}", d.letter, word(d.mode));
    if d.next_mode != d.mode {
        out += &format!(", {} from the next restart", word(d.next_mode));
    }
    let reason = d.cannot_freeze.as_ref();
    let reason = reason.map(|r| format!("Cannot be frozen: {r}"));
    let old = d.old_files_gb.map(|gb| {
        format!(
            "Old files use {gb} GB. \"rewind drives clean {}\" deletes them.",
            d.letter
        )
    });
    for line in [reason, d.note.clone(), old].into_iter().flatten() {
        out += &format!(". {}", line.trim_end_matches('.'));
    }
    out + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(line: &str) -> Cli {
        Cli::try_parse_from(line.split(' ')).unwrap()
    }

    #[test]
    fn definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn setup_options() {
        let cli = parse(
            "rewind setup --size-gb 100 --keep-outside Games --keep-outside Riot --freeze-drive d: --yes --json",
        );
        assert!(cli.json);
        assert_eq!(
            cli.command,
            Command::Setup {
                size_gb: 100,
                keep_outside: vec!["Games".into(), "Riot".into()],
                freeze_drive: vec!['D'],
                check_account: None,
                yes: true
            }
        );
    }

    #[test]
    fn a_name_can_start_with_a_dash() {
        let Command::Setup { check_account, .. } =
            parse("rewind setup --check-account=-x --yes").command
        else {
            panic!()
        };
        assert_eq!(check_account.as_deref(), Some("-x"));
    }

    #[test]
    fn drives_wait_for_their_tests() {
        for (line, wants_drives) in [
            ("rewind setup --yes", false),
            ("rewind thaw", false),
            ("rewind setup --freeze-drive D --yes", true),
            ("rewind drives set D frozen", true),
            ("rewind drives set D thawed", true),
            ("rewind drives clean D", true),
        ] {
            let refused = check_ready(&parse(line).command).is_err();
            assert_eq!(refused, wants_drives && !DRIVES, "{line}");
        }
    }

    #[test]
    fn drives_are_single_letters() {
        assert_eq!(
            parse("rewind drives set d frozen").command,
            Command::Drives(DriveAction::Set {
                drive: 'D',
                mode: Setting::Frozen
            })
        );
        assert_eq!(
            parse("rewind drives clean E:").command,
            Command::Drives(DriveAction::Clean { drive: 'E' })
        );
        for bad in ["", ":", "1", r"D:\", r"D:\Games", "DD", "\u{e4}", "D::"] {
            assert!(
                Cli::try_parse_from(["rewind", "drives", "clean", bad]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn global_options_work_on_either_side() {
        assert!(parse("rewind --json thaw").json);
        assert!(parse("rewind thaw --no-restart").no_restart);
        assert!(!parse("rewind thaw").no_restart);
    }

    #[test]
    fn a_password_is_never_an_argument() {
        let cli = parse("rewind password change --password-stdin");
        assert!(cli.password_stdin);
        assert_eq!(cli.command, Command::Password(PasswordAction::Change));
        assert!(Cli::try_parse_from(["rewind", "password", "check", "secret"]).is_err());
    }

    #[test]
    fn too_small_a_disk_is_refused() {
        assert!(Cli::try_parse_from(["rewind", "setup", "--size-gb", "10"]).is_err());
    }
}
