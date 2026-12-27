use super::disk;
pub use crate::config::SignInScreen;
use crate::names::SERVICE;
use crate::page_file;
use anyhow::{Context, Result, ensure};
use std::io::ErrorKind;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY, RegFlushKey};
use winreg::enums::{
    HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_QUERY_VALUE, KEY_READ, REG_BINARY, REG_OPTION_VOLATILE,
};
use winreg::{RegKey, RegValue};

const KEY: &str = r"SOFTWARE\Rewind";
/// Disappears when Windows stops, so an old value is never copied into a new session.
const RUNNING: &str = r"SOFTWARE\Rewind\Running";
const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const CONTROL: &str = r"SYSTEM\CurrentControlSet\Control";

fn machine() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

fn number(key: &str, name: &str) -> Option<u32> {
    machine().open_subkey(key).ok()?.get_value(name).ok()
}

fn string(key: &str, name: &str) -> Option<String> {
    machine().open_subkey(key).ok()?.get_value(name).ok()
}

pub fn session_used() -> Result<bool> {
    match machine()
        .open_subkey(KEY)
        .and_then(|k| k.get_value::<u32, _>("SessionUsed"))
    {
        Ok(v) => Ok(v != 0),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).context("Could not read the used mark of this session"),
    }
}

pub fn mark_session_used() -> Result<()> {
    let (key, _) = machine().create_subkey(KEY)?;
    key.set_value("SessionUsed", &1u32)?;
    flush(&key)
}

/// The boot settings are a part of the registry too, in a file next to the boot manager.
pub fn flush_boot_settings() -> Result<()> {
    let key = machine()
        .open_subkey_with_flags("BCD00000000", KEY_QUERY_VALUE)
        .context("Could not open the boot settings")?;
    flush(&key)
}

/// Returns only after the changes are written.
fn flush(key: &RegKey) -> Result<()> {
    let result = unsafe { RegFlushKey(HKEY(key.raw_handle() as _)) };
    ensure!(
        result == ERROR_SUCCESS,
        "The registry could not be flushed: {result:?}"
    );
    Ok(())
}

/// Written by the service for `status`, which may not have the rights to ask bcdedit.
pub fn note_running(name: &str, value: &str) -> Result<()> {
    machine().create_subkey(KEY)?;
    let (key, _) =
        machine().create_subkey_with_options_flags(RUNNING, REG_OPTION_VOLATILE, KEY_ALL_ACCESS)?;
    key.set_value(name, &value)?;
    Ok(())
}

pub fn running(name: &str) -> Option<String> {
    string(RUNNING, name)
}

/// How far the service is in this start of Windows. Missing until the boot rules have succeeded.
pub const PREPARED: &str = "Prepared";
pub const RESTARTING: &str = "restarting";

/// Noted by the disk watch for `status`. Empty when all is well again.
pub const DISK_FULL: &str = "DiskFull";

/// Bytes, set by the service when a layer can neither be locked in nor started.
pub const ROOM_NEEDED: &str = "RoomNeeded";
/// One sentence that belongs to it.
pub const WHY_NOT_LOCKED: &str = "WhyNotLocked";

/// Set by the service in a thawed layer that did not take its full size.
pub const LAYER_GROWS: &str = "LayerGrows";

const EXPAND: &str = "VirtualDiskExpandOnMount";

/// Name of the settings of the driver for virtual disks, in the SYSTEM hive `name` under HKLM.
fn virtual_disks(name: &str) -> Result<String> {
    let set = number(&format!(r"{name}\Select"), "Default").context("The hive has no settings")?;
    Ok(format!(
        r"{name}\ControlSet{set:03}\Services\FsDepends\Parameters"
    ))
}

/// Whether the virtual disk that Windows runs from grows with what is written, instead of taking its
/// full size at the start.
pub fn disks_grow(name: &str) -> bool {
    virtual_disks(name).is_ok_and(|key| number(&key, EXPAND) == Some(4))
}

/// From the next start of the Windows that uses this hive. 1 is what Windows comes with.
pub fn let_disks_grow(name: &str, on: bool) -> Result<()> {
    let (key, _) = machine().create_subkey(virtual_disks(name)?)?;
    key.set_value(EXPAND, &if on { 4u32 } else { 1 })?;
    flush(&key)
}

const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const AUTOMATIC: &str = "AutoAdminLogon";
const USER: &str = "DefaultUserName";

/// The account that Windows signs in by itself. Never looks at its password.
pub fn signs_in() -> Option<String> {
    let on = string(WINLOGON, AUTOMATIC).is_some_and(|value| value.trim() == "1");
    let on = on || number(WINLOGON, AUTOMATIC) == Some(1);
    on.then(|| string(WINLOGON, USER).unwrap_or_default())
}

pub fn sign_in_screen() -> SignInScreen {
    let automatic = string(WINLOGON, AUTOMATIC);
    SignInScreen {
        automatic: automatic.or_else(|| Some(number(WINLOGON, AUTOMATIC)?.to_string())),
        user: string(WINLOGON, USER),
        domain: string(WINLOGON, "DefaultDomainName"),
        title: string(POLICIES, "legalnoticecaption"),
        text: string(POLICIES, "legalnoticetext"),
    }
}

pub fn set_sign_in_screen(screen: &SignInScreen) -> Result<()> {
    for (key, name, value) in [
        (WINLOGON, AUTOMATIC, &screen.automatic),
        (WINLOGON, USER, &screen.user),
        (WINLOGON, "DefaultDomainName", &screen.domain),
        (POLICIES, "legalnoticecaption", &screen.title),
        (POLICIES, "legalnoticetext", &screen.text),
    ] {
        let (key, _) = machine().create_subkey(key)?;
        let result = match value {
            Some(value) => key.set_value(name, value),
            None => key.delete_value(name),
        };
        match result {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("Could not change {name}"));
            }
            _ => {}
        }
        flush(&key)?;
    }
    Ok(())
}

/// The accounts and their passwords are a part of the registry too.
pub fn flush_accounts() -> Result<()> {
    let key = machine()
        .open_subkey_with_flags("SAM", KEY_QUERY_VALUE)
        .context("Could not open the accounts")?;
    flush(&key)
}

pub fn computer_name() -> Option<String> {
    let key = format!(r"{CONTROL}\ComputerName\ActiveComputerName");
    string(&key, "ComputerName")
}

/// What Rewind noted in the original Windows.
pub fn forget_notes() -> Result<()> {
    match machine().delete_subkey_all(KEY) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).context("Could not remove the notes of Rewind")
        }
        _ => Ok(()),
    }
}

/// Page files that Windows uses now, such as `D:\pagefile.sys`.
pub fn page_files() -> Vec<String> {
    let key = format!(r"{CONTROL}\Session Manager\Memory Management");
    let files = machine()
        .open_subkey(key)
        .and_then(|k| k.get_value::<Vec<String>, _>("ExistingPageFiles"))
        .unwrap_or_default();
    let files = files.iter().map(|f| f.trim_start_matches(r"\??\"));
    files
        .filter(|f| f.as_bytes().get(1) == Some(&b':'))
        .map(String::from)
        .collect()
}

/// What Windows is asked to use, such as `C:\pagefile.sys 1024 4096`.
pub fn page_file_settings() -> Vec<String> {
    let key = format!(r"{CONTROL}\Session Manager\Memory Management");
    let settings = machine()
        .open_subkey(key)
        .and_then(|k| k.get_value::<Vec<String>, _>("PagingFiles"));
    let settings = settings.unwrap_or_default().into_iter();
    settings.filter(|line| !line.trim().is_empty()).collect()
}

const DRIVES: &str = r"SYSTEM\MountedDevices";
const LETTER: &str = r"\DosDevices\";

/// The list in which Windows remembers drive letters, and what stands for a volume
/// `\\?\Volume{...}\` in it. That list does not have the name of every volume.
fn remembered(volume: &str, rights: u32) -> Result<(RegKey, Vec<u8>)> {
    let drives = machine().open_subkey_with_flags(DRIVES, rights)?;
    Ok((drives, disk::unique_id(volume)?))
}

/// The letter that a volume had, such as `Y:`, or the one that the page file needs.
pub fn wanted_letter(volume: &str) -> Result<Option<String>> {
    let (drives, id) = remembered(volume, KEY_READ)?;
    let mut others = Vec::new();
    let mut own = Vec::new();
    for value in drives.enum_values() {
        let (name, value) = value?;
        if let Some(letter) = name.strip_prefix(LETTER) {
            let list = if *value.bytes == *id {
                &mut own
            } else {
                &mut others
            };
            list.push(letter.to_uppercase());
        }
    }
    let page_file = page_file::letter(&page_file_settings()).map(|letter| format!("{letter}:"));
    let page_file = page_file.filter(|letter| !others.contains(letter));
    Ok(match page_file {
        Some(letter) if own.is_empty() || own.contains(&letter) => Some(letter),
        _ => own.into_iter().next(),
    })
}

/// Gives a volume this letter from the next start on. Now it stays without one.
pub fn remember_letter(volume: &str, letter: &str) -> Result<()> {
    let (drives, id) = remembered(volume, KEY_ALL_ACCESS)?;
    let name = format!("{LETTER}{letter}");
    match drives.get_raw_value(&name) {
        Ok(now) => ensure!(*now.bytes == *id, "{letter} belongs to another drive"),
        Err(e) if e.kind() == ErrorKind::NotFound => drives.set_raw_value(
            &name,
            &RegValue {
                bytes: id.as_slice().into(),
                vtype: REG_BINARY,
            },
        )?,
        Err(e) => return Err(e.into()),
    }
    // These say that a volume should have no letter.
    let values = drives.enum_values().collect::<std::io::Result<Vec<_>>>()?;
    for (name, value) in values {
        if name.starts_with('#') && *value.bytes == *id {
            drives.delete_value(name)?;
        }
    }
    flush(&drives)
}

/// Whether Windows gives a volume this letter at the next start, and has no note against it.
#[cfg(test)]
pub fn has_letter(volume: &str, letter: &str) -> bool {
    let (drives, id) = remembered(volume, KEY_READ).unwrap();
    let values = drives.enum_values().map(Result::unwrap);
    let own = values.filter(|(_, value)| *value.bytes == *id);
    let names: Vec<_> = own.map(|(name, _)| name).collect();
    println!("The list has {names:?}");
    names.contains(&format!("{LETTER}{letter}")) && !names.iter().any(|n| n.starts_with('#'))
}

/// Windows keeps a note about every volume whose letter was taken away.
#[cfg(test)]
pub fn forget_volume(volume: &str) {
    let (drives, id) = remembered(volume, KEY_ALL_ACCESS).unwrap();
    let values: Vec<_> = drives.enum_values().map(Result::unwrap).collect();
    for (name, value) in values {
        if *value.bytes == *id {
            drives.delete_value(name).unwrap();
        }
    }
}

pub fn flush_letters() -> Result<()> {
    flush(&machine().open_subkey_with_flags(DRIVES, KEY_QUERY_VALUE)?)
}

/// When this Windows was last shut down, in seconds since 1970.
pub fn last_stop() -> Option<u64> {
    let key = machine().open_subkey(format!(r"{CONTROL}\Windows")).ok()?;
    let value = key.get_raw_value("ShutdownTime").ok()?;
    // Units of 100 ns since 1601.
    let time = u64::from_le_bytes(value.bytes.get(..8)?.try_into().ok()?);
    (time / 10_000_000).checked_sub(11_644_473_600)
}

/// Starts the tray in this Windows for every account, or no more.
pub fn start_tray(program: Option<&str>) -> Result<()> {
    let (run, _) = machine().create_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run")?;
    let result = match program {
        Some(program) => run.set_value("Rewind", &format!("\"{program}\" --tray")),
        None => run.delete_value("Rewind"),
    };
    match result {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).context("Could not change which programs start with Windows")
        }
        _ => Ok(()),
    }
}

pub fn build() -> u32 {
    string(CURRENT_VERSION, "CurrentBuildNumber")
        .and_then(|b| b.parse().ok())
        .unwrap_or(0)
}

pub fn edition() -> String {
    string(CURRENT_VERSION, "EditionID").unwrap_or_default()
}

pub fn version() -> String {
    string(CURRENT_VERSION, "DisplayVersion").unwrap_or_default()
}

pub fn architecture() -> String {
    // The environment of this process would say AMD64 on an ARM PC too.
    string(
        &format!(r"{CONTROL}\Session Manager\Environment"),
        "PROCESSOR_ARCHITECTURE",
    )
    .unwrap_or_default()
}

pub fn secure_boot() -> Option<bool> {
    number(
        &format!(r"{CONTROL}\SecureBoot\State"),
        "UEFISecureBootEnabled",
    )
    .map(|v| v != 0)
}

/// Changes the SYSTEM registry of the copied Windows, loaded as `HKLM\<name>`.
/// `real` is the letter that the original Windows drive gets there, instead of C:.
pub fn prepare_system(name: &str, program: &str, real: &str, page_file: &str) -> Result<()> {
    let root = machine().open_subkey_with_flags(name, KEY_ALL_ACCESS)?;

    // The copy remembers the old disk as C:. Forgetting that makes Windows give C: to the disk it
    // starts from. All other drives keep their letters, or games on D: would suddenly be on E:.
    let mounted = root.open_subkey_with_flags("MountedDevices", KEY_ALL_ACCESS)?;
    let names = mounted
        .enum_values()
        .map(|v| v.map(|(name, _)| name))
        .collect::<std::io::Result<Vec<_>>>()?;
    let (letter, c) = (r"\DosDevices\", r"\DosDevices\C:");
    if let Ok(old_disk) = mounted.get_raw_value(c) {
        mounted.set_raw_value(format!("{letter}{real}"), &old_disk)?;
    }
    for value in names {
        if !value.starts_with(letter) || value.eq_ignore_ascii_case(c) {
            mounted.delete_value(value)?;
        }
    }

    let number: u32 = root.open_subkey("Select")?.get_value("Default")?;
    let set = root.open_subkey_with_flags(format!("ControlSet{number:03}"), KEY_ALL_ACCESS)?;
    // Windows cannot put a page file inside a disk it starts from, so C: would leave the PC without
    // one. If it could choose, it could take a drive that is frozen later.
    let (memory, _) = set.create_subkey(r"Control\Session Manager\Memory Management")?;
    memory.set_value("PagingFiles", &vec![page_file])?;
    for old in ["ExistingPageFiles", "TempPageFile", "PagefileOnOsVolume"] {
        match memory.delete_value(old) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }

    let (service, _) = set.create_subkey(format!(r"Services\{SERVICE}"))?;
    service.set_value("Type", &0x10u32)?; // its own process
    service.set_value("Start", &2u32)?; // automatic
    service.set_value("ErrorControl", &1u32)?;
    // One of the first groups that Windows starts. Until the session is marked as used, a power cut
    // would let its changes pass as clean.
    service.set_value("Group", &"Event Log")?;
    service.set_value("ImagePath", &format!("\"{program}\" service"))?;
    service.set_value("ObjectName", &"LocalSystem")?;
    service.set_value("DisplayName", &"Rewind")?;
    service.set_value(
        "Description",
        &"Makes the next restart of this PC clean, and does what the owner asks for.",
    )?;
    // Without this, a customer could start Safe Mode to use a session that is never marked as used.
    for mode in ["Minimal", "Network"] {
        let (key, _) = set.create_subkey(format!(r"Control\SafeBoot\{mode}\{SERVICE}"))?;
        key.set_value("", &"Service")?;
    }
    Ok(())
}

/// Changes the registry of one account in the copied Windows, loaded as `HKLM\\<name>`.
/// This is the policy "Turn off notification area cleanup", which exists only per account.
pub fn show_all_tray_icons(name: &str) -> Result<()> {
    let root = machine().open_subkey_with_flags(name, KEY_ALL_ACCESS)?;
    let path = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    root.create_subkey(path)?
        .0
        .set_value("NoAutoTrayNotify", &1u32)?;
    Ok(())
}

/// Changes the SOFTWARE registry of the copied Windows, loaded as `HKLM\<name>`.
pub fn prepare_software(name: &str, tray: Option<&str>) -> Result<()> {
    let root = machine().open_subkey_with_flags(name, KEY_ALL_ACCESS)?;
    match root.delete_subkey_all("Rewind") {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // Windows would protect the real disk with restore points, because it knows that drive by its
    // name from the original. They take space that nobody expects, and Rewind restores this PC.
    let clients = r"Microsoft\Windows NT\CurrentVersion\SPP\Clients";
    match root.open_subkey_with_flags(clients, KEY_ALL_ACCESS) {
        Ok(clients) => match clients.delete_value("{09F7EDC5-294E-4180-AF6A-FB0E6A0E9513}") {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        },
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let (restore, _) = root.create_subkey(r"Policies\Microsoft\Windows NT\SystemRestore")?;
    restore.set_value("DisableSR", &1u32)?;
    // The owner updates while thawed. A frozen PC would download the same updates every day.
    let (updates, _) = root.create_subkey(r"Policies\Microsoft\Windows\WindowsUpdate\AU")?;
    updates.set_value("NoAutoUpdate", &1u32)?;
    if let Some(program) = tray {
        let (run, _) = root.create_subkey(r"Microsoft\Windows\CurrentVersion\Run")?;
        run.set_value("Rewind", &format!("\"{program}\" --tray"))?;
    }
    Ok(())
}
