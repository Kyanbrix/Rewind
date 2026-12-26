use crate::names::SERVICE;
use anyhow::{Context, Result, ensure};
use std::io::ErrorKind;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY, RegFlushKey};
use winreg::RegKey;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_QUERY_VALUE, REG_OPTION_VOLATILE};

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

pub fn is_uefi() -> bool {
    number(CONTROL, "PEFirmwareType") == Some(2)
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
    // Windows cannot put a page file inside a disk it starts from. A fixed place such as C: would
    // leave the PC without one, so by default Windows chooses the real disk and the size.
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
    // The owner updates while thawed. A frozen PC would download the same updates every day.
    let (updates, _) = root.create_subkey(r"Policies\Microsoft\Windows\WindowsUpdate\AU")?;
    updates.set_value("NoAutoUpdate", &1u32)?;
    if let Some(program) = tray {
        let (run, _) = root.create_subkey(r"Microsoft\Windows\CurrentVersion\Run")?;
        run.set_value("Rewind", &format!("\"{program}\" --tray"))?;
    }
    Ok(())
}
