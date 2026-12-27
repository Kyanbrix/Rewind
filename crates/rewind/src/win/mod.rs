pub mod accounts;
mod disk;
mod files;
mod job;
mod lock;
mod log;
mod owner;
mod page_file;
mod pipe;
mod places;
mod platform;
mod registry;
mod repair;
mod security;
pub mod service;
mod setup;
pub mod small;
pub mod status;
mod tree;
mod uninstall;
mod vhd;
mod watch;
pub mod work;

use crate::bcd::{self, Bcd};
use crate::cli::{self, Command, DriveAction, PasswordAction};
use crate::config::Config;
use crate::names::{self, CONFIG, FOLDER};
use crate::password::{self, Caller, Passwords};
use crate::tool;
use crate::wire::{self, Request};
use anyhow::{Context, Result, anyhow, bail};
use lock::{Lock, Signal};
pub use owner::Source;
use platform::Win;
use rewind_core::engine;
use rewind_core::status::Outcome;
use rewind_core::types::Booted;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, process};
use windows::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, PSID, SECURITY_MAX_SID_SIZE,
    WinBuiltinAdministratorsSid,
};
use windows::core::BOOL;

const NEEDS_ADMIN: &str = "This needs administrator rights. Open the terminal with \"Run as administrator\" and try again.";

pub fn run(command: &Command, restart: bool, source: Source) -> Result<Outcome> {
    cli::check_ready(command)?;
    if !is_admin() {
        return forward(command, restart, source);
    }
    match command {
        Command::Setup {
            size_gb,
            keep_outside,
            freeze_drive,
            check_account,
            yes,
        } => {
            let _lock = Lock::take()?;
            let wishes = setup::Wishes {
                size_gb: *size_gb,
                keep_outside,
                freeze_drives: freeze_drive,
                check_account: check_account.as_deref(),
            };
            setup::run(&wishes, *yes, restart, source)
        }
        Command::Uninstall { yes } => {
            let _lock = Lock::take()?;
            uninstall::run(*yes, source)
        }
        Command::Restart => {
            let _lock = Lock::take()?;
            restart_into_rewind()
        }
        // Asked before the lock, or a forgotten prompt would block the service.
        Command::Original => {
            let has_menu = {
                let _lock = Lock::take()?;
                Win::open()?.config.menu.is_some()
            };
            let passwords = source.ask(command, Caller::Admin, has_menu);
            let passwords = passwords.with_context(|| {
                format!(
                    "This needs the owner password. If you forgot it, run \"rewind menu\", choose \"{}\" in the menu, and sign in with the password for the original Windows.",
                    bcd::SHOWN_ORIGINAL
                )
            })?;
            execute(command, restart, &passwords, Caller::Admin)
        }
        _ => execute(
            command,
            restart,
            &source.ask(command, Caller::Admin, false)?,
            Caller::Admin,
        ),
    }
}

/// Lets the service do it, because this account may not.
fn forward(command: &Command, restart: bool, source: Source) -> Result<Outcome> {
    if !wire::is_accepted(command) {
        bail!(NEEDS_ADMIN);
    }
    // The service only runs inside Rewind.
    if let (None, _) | (_, Booted::Original) = status::locate_without_rights()? {
        bail!(NEEDS_ADMIN);
    }
    pipe::ask(&Request {
        command: command.clone(),
        restart,
        passwords: source.ask(command, Caller::Pipe, false)?,
    })
}

/// Does one owner command after checking the password. Used here and by the service.
/// The lock also means that only one password check uses its 19 MB at a time.
fn execute(
    command: &Command,
    restart: bool,
    passwords: &Passwords,
    caller: Caller,
) -> Result<Outcome> {
    let _lock = Lock::take()?;
    let mut win = Win::open()?;
    let result = change(&mut win, command, restart, passwords, caller);
    note_open_accounts(&mut win);
    match &result {
        Ok(o) => log::write(&win.paths, &format!("{command:?}: {}", o.message)),
        // Needs no password, so a customer could fill the log.
        Err(_) if *command == Command::Menu => {}
        Err(e) => log::write(&win.paths, &format!("{command:?} failed: {e:#}")),
    }
    if matches!(command, Command::Drives(_))
        && let Err(e) = Signal::WORK.send()
    {
        // The service looks again after the next start.
        log::write(&win.paths, &format!("{e:#}"));
    }
    result
}

/// A command does not fail because of this.
fn note_open_accounts(win: &mut Win) {
    if let Err(e) = win.note_open_accounts() {
        log::write(&win.paths, &format!("Could not check the accounts: {e:#}"));
    }
}

fn change(
    win: &mut Win,
    command: &Command,
    restart: bool,
    passwords: &Passwords,
    caller: Caller,
) -> Result<Outcome> {
    cli::check_ready(command)?;
    let root = win.paths.root().to_path_buf();
    if password::is_needed(command, caller, win.config.menu.is_some()) {
        owner::unlock(&root, passwords, caller)?;
    }
    match command {
        Command::Thaw => {
            win.prepare_thaw()?;
            engine::thaw(win, restart)
        }
        Command::Freeze => {
            win.check_next_start()?;
            win.check_before_freeze()?;
            engine::freeze(win, restart)
        }
        Command::Discard => win.discard(restart),
        Command::Rollback => engine::rollback(win, restart),
        Command::Repair => {
            win.check_layers()?;
            win.prepare_menu()?;
            repair::run(win, restart)
        }
        Command::Original => win.start_original_once(restart),
        Command::Menu => win.restart_into_menu(restart),
        Command::Password(PasswordAction::Check) => Ok(done("The password is right.")),
        Command::Password(PasswordAction::Change) => {
            owner::set_new(&root, passwords)?;
            Ok(done("The password is changed."))
        }
        Command::Password(PasswordAction::Reset) => {
            password::check_reset(win.booted)?;
            owner::set_new(&root, passwords)?;
            Ok(done("The new password is set."))
        }
        Command::Drives(DriveAction::Set { drive, mode }) => {
            engine::set_drive(win, *drive, (*mode).into(), restart)
        }
        Command::Drives(DriveAction::Clean { drive }) => engine::clean_drive(win, *drive),
        Command::Status
        | Command::Accounts
        | Command::Restart
        | Command::Service
        | Command::Setup { .. }
        | Command::Uninstall { .. } => bail!("This command cannot run here."),
    }
}

/// A normal restart of the original Windows would show the menu.
fn restart_into_rewind() -> Result<Outcome> {
    let (root, booted) = locate()?;
    if booted != Booted::Original {
        bail!("This works only in the original Windows.");
    }
    if let Some(root) = root
        && load_config(&root)?.menu.is_some()
    {
        // Also possible after a setup that did not finish.
        if let Ok(mut win) = Win::open() {
            note_open_accounts(&mut win);
        }
        let bcd = bcd();
        bcd.start_once(&bcd.default()?.id)?;
    }
    platform::restart()?;
    Ok(Outcome {
        ok: true,
        message: "The PC is restarting.".into(),
        will_restart: true,
    })
}

/// Seconds since 1970.
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// Success without a restart.
fn done(message: &str) -> Outcome {
    Outcome {
        ok: true,
        message: message.into(),
        will_restart: false,
    }
}

/// The same as `IsUserAnAdmin`, which would keep shell32.dll in the memory of the service.
fn is_admin() -> bool {
    let mut sid = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut size = SECURITY_MAX_SID_SIZE;
    let admins = PSID(sid.as_mut_ptr().cast());
    let mut member = BOOL(0);
    let checked = unsafe {
        CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(admins), &mut size)
            .and_then(|()| CheckTokenMembership(None, admins, &mut member))
    };
    checked.is_ok() && member.as_bool()
}

fn system_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())
}

/// For progress. When the window that reads it is gone, the work must still go on: `println!` would
/// panic.
fn say(message: &str) {
    let _ = writeln!(io::stdout(), "{message}");
}

/// Runs a program from System32 and returns what it printed.
fn native(exe: &str, args: &[&str]) -> Result<String> {
    let mut command = system_command(exe);
    command.args(args);
    output_of(command, &format!("{exe} {}", args.join(" ")))
}

fn system_command(exe: &str) -> process::Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut command = process::Command::new(format!(r"{windows}\System32\{exe}"));
    command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(process::Stdio::null());
    command
}

/// Shown like the other progress, and also in the log, where it stays if the next call does not return.
fn step(message: &str) {
    say(message);
    log::note(message);
}

fn output_of(command: process::Command, shown: &str) -> Result<String> {
    output_while(command, shown, Duration::from_secs(3 * 60), log::note)
}

fn output_while(
    mut command: process::Command,
    shown: &str,
    pause: Duration,
    waiting: fn(&str),
) -> Result<String> {
    /// Without any output or work. DISM alone is silent for 12 minutes on a fast disk.
    const LIMIT: Duration = Duration::from_secs(30 * 60);
    let waiting = |text: &str| waiting(&format!("Waiting for {shown}, {text}"));
    let out = tool::output(&mut command, pause, LIMIT, job::work_of, waiting)
        .with_context(|| format!("Could not run {shown}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let errors = String::from_utf8_lossy(&out.stderr);
        let code = out.status.code().unwrap_or(-1);
        bail!(
            "{shown} failed with code {code}: {} {}",
            text.trim(),
            errors.trim()
        );
    }
    Ok(text)
}

fn powershell(script: &str) -> Result<String> {
    let script = format!(
        "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; {script}"
    );
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ];
    Ok(native(r"WindowsPowerShell\v1.0\powershell.exe", &args)?
        .trim()
        .to_string())
}

/// For a PC that Rewind is set up on.
fn bcd_of(config: &Config) -> Bcd<impl Fn(&[&str]) -> Result<String> + use<>> {
    match config.menu {
        Some(_) => bcd().with_menu(&config.original),
        None => bcd(),
    }
}

fn bcd() -> Bcd<impl Fn(&[&str]) -> Result<String>> {
    Bcd::new(|args: &[&str]| {
        let answer = native("bcdedit.exe", args)?;
        if bcd::is_change(args) {
            flush_boot_settings()?;
        }
        Ok(answer)
    })
}

/// bcdedit returns before its change is on the disk. A power cut then starts the old entry again.
/// Seen on Windows 10 19045.
fn flush_boot_settings() -> Result<()> {
    static VOLUME: OnceLock<String> = OnceLock::new();
    let volume = match VOLUME.get() {
        Some(volume) => volume,
        None => {
            let text = native("bcdedit.exe", &["/enum", "{bootmgr}", "/v"])?;
            let volume = bcd::boot_volume(&text)
                .with_context(|| format!("Could not find where the boot settings are: {text}"))?;
            VOLUME.get_or_init(|| volume.into())
        }
    };
    registry::flush_boot_settings()?;
    files::flush_device(volume)
}

/// Where Rewind is and what Windows runs from. Needs administrator rights.
/// `None` for the folder when Rewind is not there.
fn locate() -> Result<(Option<PathBuf>, Booted)> {
    let entry = bcd()
        .current()
        .context("Could not read what Windows started from")?;
    let (drive, booted) = match entry.vhds.first() {
        None => (system_drive(), Booted::Original),
        Some(vhd) => {
            let booted = names::booted_from(&vhd.path).ok_or_else(|| {
                anyhow!(
                    "Windows runs from a virtual disk that is not Rewind's: {}",
                    vhd.path
                )
            })?;
            // Taken from the running boot entry and not searched for, so a customer's
            // USB disk with its own Rewind folder is never used.
            let drive = if vhd.volume.ends_with(':') {
                vhd.volume.clone()
            } else {
                disk::letter_for(&vhd.volume)?
            };
            (drive, booted)
        }
    };
    let root = PathBuf::from(format!(r"{drive}\{FOLDER}"));
    Ok((root.join(CONFIG).exists().then_some(root), booted))
}

fn load_config(root: &Path) -> Result<Config> {
    let path = root.join(CONFIG);
    let text =
        fs::read_to_string(&path).with_context(|| format!("Could not read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is damaged", path.display()))
}

fn save_config(root: &Path, config: &Config) -> Result<()> {
    files::write_safely(
        &root.join(CONFIG),
        serde_json::to_string_pretty(config)?.as_bytes(),
    )
}
