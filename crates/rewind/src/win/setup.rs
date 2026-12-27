//! Copies the running Windows into a virtual disk and makes the PC start from it.
//! The boot default changes last, so a failure before that leaves the PC starting as before.

use super::owner::{self, Source};
use super::platform::Win;
use super::registry::SignInScreen;
use super::uninstall::{remove_snapshot, undo};
use super::vhd::Attached;
use super::{
    accounts, bcd, disk, files, load_config, locate, log, native, now, output_of, page_file,
    places, powershell, registry, save_config, say, system_command, system_drive, tree, vhd,
};
use crate::accounts::{self as account_rules, Changed};
use crate::checks::{self, Facts};
use crate::cli::WAY_OUT;
use crate::config::{Accounts, Config};
use crate::names::{FOLDER, PROGRAMS};
use crate::page_file as page_file_rules;
use crate::password::{Record, Secret};
use anyhow::{Context, Result, anyhow, bail};
use rewind_core::engine;
use rewind_core::places::cannot_freeze_drive;
use rewind_core::platform::Platform;
use rewind_core::status::{DriveMode, Outcome};
use rewind_core::store::Paths;
use rewind_core::types::{BootTarget, Booted, Session, State};
use std::ffi::OsString;
use std::fs;
use std::os::windows::fs::symlink_dir;
use std::os::windows::process::CommandExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use windows::Win32::System::SystemInformation::{FIRMWARE_TYPE, FirmwareTypeUefi, GetFirmwareType};

/// Names under HKLM for the registry of the copied Windows while it is changed.
pub const HIVES: [&str; 3] = ["RewindSys", "RewindSoft", "RewindUser"];

/// What the owner chose.
pub struct Wishes<'a> {
    pub size_gb: u32,
    pub keep_outside: &'a [String],
    pub freeze_drives: &'a [char],
    pub check_account: Option<&'a str>,
}

/// What changes in the original Windows.
struct Closing {
    open: Vec<String>,
    new: Option<Secret>,
}

pub fn run(wishes: &Wishes, yes: bool, restart: bool, source: Source) -> Result<Outcome> {
    let Wishes {
        size_gb,
        keep_outside,
        freeze_drives,
        check_account,
    } = *wishes;
    let (_, booted) = locate()?;
    if booted != Booted::Original {
        bail!("Rewind is already running on this PC.");
    }
    let drive = system_drive();
    let root = PathBuf::from(format!(r"{drive}\{FOLDER}"));
    if root.exists() {
        bail!(
            "{} already exists. Rewind is set up, or an earlier setup did not finish. Run \"uninstall --yes\" first.",
            root.display()
        );
    }
    let mut outside = Vec::new();
    for input in keep_outside {
        let folder = checks::outside_folder(input, &drive)?;
        if !Path::new(&format!(r"{drive}\{folder}")).is_dir() {
            bail!("Folder to keep outside not found: {input}");
        }
        outside.push(folder);
    }

    println!("Checking this PC...");
    let facts = facts(&drive, size_gb, &outside)?;
    if facts.encryption.is_none() {
        println!(
            "WARNING: could not check BitLocker. Make sure device encryption is off in Settings."
        );
    }
    if registry::secure_boot() != Some(true) {
        println!(
            "WARNING: Secure Boot is off. Valorant and League of Legends may refuse to start."
        );
    }
    let mut blockers = checks::blockers(&facts);
    // Everything after this relies on it.
    if let Err(e) = super::flush_boot_settings() {
        blockers.push(format!("The boot settings cannot be saved safely: {e:#}."));
    }
    for &letter in freeze_drives {
        let facts = places::drive_facts(letter, &[], None)?;
        let reason = cannot_freeze_drive(&facts);
        blockers.extend(reason.map(|r| format!("{letter}: cannot be frozen: {r}")));
    }
    let answer = accounts::read_all()?;
    blockers.extend(answer.problem.clone());
    if let Some(folder) = places::leftovers()?.first() {
        blockers.push(format!(
            "{} is left from an earlier Rewind and can hold files. Look at it and move it away first.",
            folder.display()
        ));
    }
    if !blockers.is_empty() {
        bail!(
            "This PC is not ready. Nothing was changed. {}",
            blockers.join(" ")
        );
    }
    if !yes {
        bail!("This PC is ready. Nothing was changed. Add --yes to start the setup.");
    }

    let (password, given) = source.for_setup(&answer, check_account)?;
    let record = Record::new(&password)?;
    if WAY_OUT {
        account_rules::check(&accounts::Local, &answer, &given, &password)?;
    }
    drop(password);
    let closing = Closing {
        open: answer.open,
        new: given.new,
    };
    let config = read_settings(size_gb, outside, &drive)?;
    let paths = Paths::new(root);
    if let Err(e) = create_folder(&paths, &config, &record).and_then(|()| {
        log::start(&paths);
        stop_at_bugs(|| install(&paths, &drive, freeze_drives, &closing))
    }) {
        log::write(&paths, &format!("Setup failed: {e:#}"));
        say("Setup failed. Putting everything back...");
        let config = load_config(paths.root()).unwrap_or(config);
        let new = closing.new.as_ref().map(|new| new.as_str());
        return Err(match undo(&paths, config, new) {
            Ok(keep) if keep.is_empty() => {
                e.context("Setup failed and everything was put back")
            }
            // The accounts must come last.
            Ok(keep) => anyhow!(
                "Setup failed and everything else was put back: {e:#}.{}",
                account_rules::kept(&keep)
            ),
            Err(undo) => e.context(format!(
                "Setup failed, and putting everything back failed too ({undo:#}). Run \"uninstall --yes\". Setup failed because"
            )),
        });
    }

    let mut message = "Rewind is set up. After a restart, this PC runs from a throwaway session. \
                       If the original Windows starts instead, this PC is not protected. \
                       To reach the original Windows later, run \"rewind original\"."
        .to_string();
    if checks::is_windows_11(registry::build()) {
        // Windows 11 has no supported setting for this. The one behind its Settings page appears
        // only after the icon was shown once, per account, and is not documented.
        message += " Windows 11 may hide the Rewind icon behind the arrow by the clock. To always show it, thaw this PC, \
                    turn it on in Settings > Personalization > Taskbar > Other system tray icons, and freeze again.";
    }
    log::write(&paths, &message);
    let mut will_restart = false;
    if restart {
        match Win::for_setup(paths, config).reboot() {
            Ok(()) => will_restart = true,
            Err(e) => message += &format!(" Restart the PC by hand: {e:#}"),
        }
    }
    Ok(Outcome {
        ok: true,
        message,
        will_restart,
    })
}

/// Not from `PEFirmwareType` in the registry, which an installed Windows does not have.
fn is_uefi() -> Result<bool> {
    let mut firmware = FIRMWARE_TYPE::default();
    unsafe { GetFirmwareType(&mut firmware) }
        .context("Could not find out whether this PC starts in UEFI mode")?;
    Ok(firmware == FirmwareTypeUefi)
}

fn facts(drive: &str, size_gb: u32, outside: &[String]) -> Result<Facts> {
    let encryption = powershell(&format!(
        "$v = Get-CimInstance -Namespace root/cimv2/Security/MicrosoftVolumeEncryption -ClassName Win32_EncryptableVolume -Filter \"DriveLetter='{drive}'\"; \
         (Invoke-CimMethod -InputObject $v -MethodName GetConversionStatus).ConversionStatus"
    ));
    let (free, total) = disk::space(Path::new(&format!(r"{drive}\")))?;
    let folders: u64 = outside
        .iter()
        .map(|f| files::folder_size(Path::new(&format!(r"{drive}\{f}"))))
        .sum();
    let system: u64 = root_files(drive)
        .iter()
        .filter(|(name, _)| {
            ["pagefile.sys", "hiberfil.sys", "swapfile.sys"].contains(&name.as_str())
        })
        .map(|(_, size)| size)
        .sum();
    Ok(Facts {
        build: registry::build(),
        edition: registry::edition(),
        architecture: registry::architecture(),
        uefi: is_uefi()?,
        file_system: disk::file_system(drive)?,
        encryption: encryption.ok().and_then(|s| s.parse().ok()),
        free,
        data: (total - free).saturating_sub(folders + system),
        size_gb,
        page_file: page_file::can_grow(Path::new(&format!(r"{drive}\")), Booted::Original)?,
    })
}

/// Names in lower case and sizes. Listing also shows files that Windows keeps locked.
fn root_files(drive: &str) -> Vec<(String, u64)> {
    let entries = fs::read_dir(format!(r"{drive}\"))
        .into_iter()
        .flatten()
        .flatten();
    entries
        .filter_map(|e| {
            Some((
                e.file_name().to_string_lossy().to_lowercase(),
                e.metadata().ok()?.len(),
            ))
        })
        .collect()
}

fn read_settings(size_gb: u32, keep_outside: Vec<String>, drive: &str) -> Result<Config> {
    let bcd = bcd();
    Ok(Config {
        original: bcd.current()?.id,
        default: bcd.default()?.id,
        timeout: bcd.timeout()?,
        // This file exists exactly when hibernation, and so Fast Startup, is on.
        hibernate: root_files(drive)
            .iter()
            .any(|(name, _)| name == "hiberfil.sys"),
        size_gb,
        keep_outside,
        snapshot: None,
        password_set: false,
        original_asked: now()?,
        free_before_thaw: None,
        setup_done: false,
        sessions_grow: false,
        damaged_layer: None,
        accounts: None,
        menu: None,
        original_open: None,
    })
}

/// The config is saved before anything outside this folder changes, so uninstall can always undo.
fn create_folder(paths: &Paths, config: &Config, password: &Record) -> Result<()> {
    let root = paths.root();
    fs::create_dir(root).with_context(|| format!("Could not create {}", root.display()))?;
    save_config(root, config)?;
    // SYSTEM and Administrators may do everything. Users may read the files directly in it,
    // such as state.json, but not the disks.
    let rights = [
        "*S-1-5-18:(OI)(CI)F",
        "*S-1-5-32-544:(OI)(CI)F",
        "*S-1-5-32-545:(OI)(NP)RX",
    ];
    let name = root.to_string_lossy();
    native(
        "icacls.exe",
        &[
            &name,
            "/inheritance:r",
            "/grant:r",
            rights[0],
            rights[1],
            rights[2],
        ],
    )?;
    for folder in [paths.disks(), root.join(owner::FOLDER)] {
        fs::create_dir(&folder)
            .with_context(|| format!("Could not create {}", folder.display()))?;
    }
    let private = root.join(owner::FOLDER);
    let name = private.to_string_lossy();
    native(
        "icacls.exe",
        &[&name, "/inheritance:r", "/grant:r", rights[0], rights[1]],
    )?;
    owner::set(root, password)
}

/// Everything must be put back after a panic too.
fn stop_at_bugs(work: impl FnOnce() -> Result<()>) -> Result<()> {
    panic::catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|panic| {
        let text = (panic.downcast_ref::<String>().map(String::as_str))
            .or(panic.downcast_ref::<&str>().copied());
        bail!("Stopped by a bug: {}", text.unwrap_or("no details"))
    })
}

fn install(paths: &Paths, drive: &str, freeze_drives: &[char], closing: &Closing) -> Result<()> {
    let step = |message: &str| {
        say(message);
        log::write(paths, message);
    };
    // A crash in Windows' own code cannot be caught. The last line in the log then tells where.
    let note = |message: &str| log::write(paths, message);
    let root = paths.root();
    let mut config = load_config(root)?;
    note("Trying out virtual disks");
    try_out(paths, drive).context("Virtual disks do not work on this PC")?;
    note("Saving the boot settings");
    bcd().export(&root.join("bcd-backup").to_string_lossy())?;
    // Fast Startup leaves this volume half asleep, and writing to it from another Windows can corrupt it.
    note("Turning off Fast Startup");
    native("powercfg.exe", &["/hibernate", "off"])?;

    step(
        "Copying this Windows, part 1 of 2. Both parts together normally take about 30 minutes, longer with many files or a hard disk. Nothing new may appear here for a long time, and that is normal. Do not switch off this PC...",
    );
    let image = capture(paths, &mut config, drive)?;
    step(
        "Copying this Windows, part 2 of 2. 10 minutes or more is normal, also without anything new here. Do not switch off this PC...",
    );
    let base = paths.layer(0);
    let letter = disk::free_letter()?;
    let attached = Attached::create(&base, root, u64::from(config.size_gb) << 10, &letter)?;
    let target = format!(r"{letter}\");
    let (from, to) = (
        format!("/ImageFile:{}", image.display()),
        format!("/ApplyDir:{target}"),
    );
    native("dism.exe", &["/Apply-Image", &from, "/Index:1", &to])?;
    files::delete(&image)?;
    step("Preparing the copied Windows...");
    prepare_copy(&letter, &config, drive)?;
    note("Closing the new disk");
    files::flush_volume(Path::new(&target))?;
    attached.close().context("Could not close the new disk")?;
    note("Copying the programs");
    copy_programs(root)?;

    step("Creating the sessions...");
    let mut win = Win::for_setup(Paths::new(root), config);
    note("Creating the template");
    win.create_template(0)?;
    for session in [Session::A, Session::B] {
        note(&format!("Creating session {session:?}"));
        win.refresh_session(session, 0)?;
    }
    note("Saving the state");
    win.save_state(&State::installed())?;
    for letter in freeze_drives {
        step(&format!(
            "Copying drive {letter}:. Large drives take hours..."
        ));
        for outcome in [
            engine::set_drive(&mut win, *letter, DriveMode::Frozen, false)?,
            engine::finish_work(&mut win)?,
        ] {
            if !outcome.ok {
                bail!(outcome.message);
            }
            log::write(paths, &outcome.message);
        }
    }
    // If Rewind's disks cannot start, Windows starts this one without a message.
    let tray = root.join(PROGRAMS[1]);
    if tray.exists() {
        note("Registering the window");
        registry::start_tray(Some(&tray.to_string_lossy()))?;
    }
    if WAY_OUT {
        step("Closing the original Windows for customers...");
        let new = closing.new.as_ref().map(|new| new.as_str());
        accounts::protect(
            &closing.open,
            new,
            |changed: &[Changed], screen: &SignInScreen| {
                win.config.accounts = Some(Accounts {
                    changed: changed.to_vec(),
                    screen: screen.clone(),
                });
                save_config(root, &win.config)
            },
        )?;
        note("Changing the boot menu");
        win.config.menu = Some(bcd().read_menu(&win.config.original)?);
        save_config(root, &win.config)?;
        win.prepare_menu()?;
    } else {
        // A menu would let customers start the original Windows.
        bcd().set_timeout(Some(0))?;
    }
    note("Changing what starts next");
    win.set_default(BootTarget::Session(Session::A))?;
    win.note_setup_done()
}

/// Copies the running Windows into an image file, from a snapshot so open files are safe to read.
fn capture(paths: &Paths, config: &mut Config, drive: &str) -> Result<PathBuf> {
    let root = paths.root();
    let (id, device) = places::take_snapshot(&format!(r"{drive}\"))?;
    config.snapshot = Some(id.clone());
    save_config(root, config)?;

    let image = root.join("capture.wim");
    let link = root.join("snapshot");
    let captured = capture_from(&device, &link, &image, config);
    if link.symlink_metadata().is_ok() {
        fs::remove_dir(&link).context("Could not remove the snapshot link")?;
    }
    remove_snapshot(&id)?;
    config.snapshot = None;
    save_config(root, config)?;
    captured?;

    let size = powershell(&format!(
        "(Get-WindowsImage -ImagePath '{}' -Index 1).ImageSize",
        image.display()
    ))?;
    let size: u64 = size
        .parse()
        .with_context(|| format!("Unexpected image size: {size}"))?;
    if !checks::image_fits(size, config.size_gb) {
        bail!(
            "This Windows is {} GB, too big for a {} GB disk. Use --keep-outside for game folders, or a larger --size-gb.",
            size / checks::GB,
            config.size_gb
        );
    }
    Ok(image)
}

fn capture_from(device: &str, link: &Path, image: &Path, config: &Config) -> Result<()> {
    let exclusions = image.with_extension("ini");
    fs::write(
        &exclusions,
        checks::capture_exclusions(&config.keep_outside),
    )?;
    symlink_dir(format!(r"{device}\"), link).context("Could not open the snapshot")?;
    let image = format!("/ImageFile:{}", image.display());
    let from = format!(r"/CaptureDir:{}\", link.display());
    let list = format!("/ConfigFile:{}", exclusions.display());
    native(
        "dism.exe",
        &[
            "/Capture-Image",
            &image,
            &from,
            "/Name:Rewind",
            &list,
            "/Compress:fast",
        ],
    )?;
    files::delete(&exclusions)
}

fn prepare_copy(letter: &str, config: &Config, drive: &str) -> Result<()> {
    let hives = format!(r"{letter}\Windows\System32\config");
    let program = format!(r"{drive}\Program Files\Rewind\{}", PROGRAMS[0]);
    with_hive(HIVES[0], &format!(r"{hives}\SYSTEM"), |name| {
        let real = disk::free_letter()?;
        let page_file = page_file_rules::setting(&real, page_file::for_copy(drive)?);
        registry::prepare_system(name, &program, &real, &page_file)
    })?;
    with_hive(HIVES[1], &format!(r"{hives}\SOFTWARE"), |name| {
        let window = std::env::current_exe()?.with_file_name(PROGRAMS[1]);
        let tray = format!(r"{drive}\Program Files\Rewind\{}", PROGRAMS[1]);
        registry::prepare_software(name, window.exists().then_some(tray.as_str()))
    })?;

    if !checks::is_windows_11(registry::build()) {
        show_tray_icon(letter);
    }

    // DISM read the drive through a link, and gave its root the rights of that link: only for
    // administrators. New folders and links in it take their rights from it.
    let (original, copy) = (root_of(drive), root_of(letter));
    tree::use_backup_rights()?;
    tree::copy_root(&original, &copy)?;

    let programs = PathBuf::from(format!(r"{letter}\Program Files\Rewind"));
    fs::create_dir_all(&programs)?;
    copy_programs(&programs)?;

    // Folders that stay on the real disk are reached through a junction at the same path.
    let volume = disk::volume_name(drive)?;
    for folder in &config.keep_outside {
        let link = PathBuf::from(format!(r"{letter}\{folder}"));
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent)?;
        }
        // DISM can leave the excluded folder there, empty.
        let _ = fs::remove_dir(&link);
        let mut command = system_command("cmd.exe");
        command.raw_arg(format!(
            "/c mklink /j \"{}\" \"{volume}{folder}\"",
            link.display()
        ));
        output_of(command, &format!("mklink for {folder}"))?;
        // Without the right to list the link, the folder looks empty.
        tree::copy_rights(&original.join(folder), &link)?;
    }

    let lost = tree::differences(&original, &copy, &sample(&original, &config.keep_outside));
    log::note(&match lost.len() {
        0 => "The copy has the same rights, attributes and links as the original".into(),
        n => format!("The copy is different in {n} places:"),
    });
    lost.iter().take(100).for_each(|line| log::note(line));
    Ok(())
}

fn root_of(drive: &str) -> PathBuf {
    PathBuf::from(format!(r"{drive}\"))
}

/// What matters most for Windows and for the people who use it: everything in the root, and some
/// folders and links that every program expects.
fn sample(original: &Path, keep_outside: &[String]) -> Vec<PathBuf> {
    const WINDOWS: [&str; 14] = [
        r"Program Files\Common Files",
        r"Program Files\WindowsApps",
        r"Program Files (x86)\Common Files",
        r"ProgramData\Application Data",
        r"ProgramData\Microsoft",
        r"ProgramData\Microsoft\Windows\Start Menu",
        r"Windows\System32",
        r"Windows\System32\config",
        r"Windows\System32\Tasks",
        r"Windows\SysWOW64",
        r"Windows\Installer",
        r"Windows\Temp",
        r"Windows\WinSxS",
        r"Windows\explorer.exe",
    ];
    const USER: [&str; 8] = [
        "AppData",
        r"AppData\Local",
        r"AppData\Local\Application Data",
        r"AppData\Local\Packages",
        r"AppData\Local\Temp",
        r"AppData\Roaming",
        "Desktop",
        "Local Settings",
    ];
    let names = |folder: &Path| {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        entries.map(|e| e.file_name()).collect::<Vec<_>>()
    };
    let is_copied = |name: &OsString| {
        let left_out = checks::NOT_COPIED.iter().map(|path| &path[1..]);
        !left_out
            .chain(keep_outside.iter().map(String::as_str))
            .any(|path| name.eq_ignore_ascii_case(path))
    };
    let mut out: Vec<PathBuf> = names(original)
        .into_iter()
        .filter(is_copied)
        .map(PathBuf::from)
        .collect();
    out.extend(WINDOWS.map(PathBuf::from));
    for name in names(&original.join("Users")) {
        let user = Path::new("Users").join(name);
        out.extend(USER.map(|folder| user.join(folder)));
        out.push(user);
    }
    out
}

/// Does in seconds what would otherwise fail only after the long copy.
fn try_out(paths: &Paths, drive: &str) -> Result<()> {
    vhd::try_out(&paths.disks())?;
    let (file, letter) = (paths.disks().join("test-root.vhdx"), disk::free_letter()?);
    let disk = Attached::create(&file, paths.root(), 256, &letter)?;
    let root = root_of(&letter);
    tree::use_backup_rights()?;
    tree::set_attributes(&root, 0)?;
    tree::copy_root(&root_of(drive), &root)?;
    disk.close()?;
    files::delete(&file)
}

/// For every account and, through `Default`, for new ones. The original Windows is not changed,
/// so uninstall has nothing to undo.
fn show_tray_icon(letter: &str) {
    for user in fs::read_dir(format!(r"{letter}\Users"))
        .into_iter()
        .flatten()
        .flatten()
    {
        // Links such as `Default User` point outside the copy.
        if !user.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let hive = user.path().join("NTUSER.DAT");
        if hive.exists()
            && let Err(e) = with_hive(
                HIVES[2],
                &hive.to_string_lossy(),
                registry::show_all_tray_icons,
            )
        {
            // Rewind works without it.
            say(&format!(
                "WARNING: the tray icon may be hidden for {}: {e:#}",
                user.file_name().display()
            ));
        }
    }
}

pub fn with_hive(name: &str, file: &str, change: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    let key = format!(r"HKLM\{name}");
    native("reg.exe", &["load", &key, file])?;
    let changed = change(name).with_context(|| format!("Could not change {file}"));
    let mut unloaded = native("reg.exe", &["unload", &key]);
    // Virus scanners can hold it open for a moment.
    for _ in 0..20 {
        if unloaded.is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(500));
        unloaded = native("reg.exe", &["unload", &key]);
    }
    changed.and(unloaded.map(drop))
}

fn copy_programs(to: &Path) -> Result<()> {
    let this = std::env::current_exe().context("Could not find this program")?;
    files::copy_safely(&this, &to.join(PROGRAMS[0]))?;
    let window = this.with_file_name(PROGRAMS[1]);
    if window.exists() {
        files::copy_safely(&window, &to.join(PROGRAMS[1]))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bug_is_an_error_and_is_logged() {
        let root = std::env::temp_dir().join(format!("rewind-bug-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        log::start(&Paths::new(&root));
        let empty: &[u8] = &[];
        let error = stop_at_bugs(|| {
            let _ = empty[root.as_os_str().len()];
            Ok(())
        });
        let error = error.unwrap_err().to_string();
        assert!(error.contains("index out of bounds"), "{error}");
        let log = fs::read_to_string(root.join("rewind.log")).unwrap();
        assert!(
            log.contains("setup.rs") && log.contains("index out of bounds"),
            "{log}"
        );
        assert!(stop_at_bugs(|| Ok(())).is_ok());
        fs::remove_dir_all(&root).unwrap();
    }
}
