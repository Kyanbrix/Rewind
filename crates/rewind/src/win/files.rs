//! File changes that survive a power cut: finish a temporary file, flush it, rename it, flush the rename.

use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_DELAY_UNTIL_REBOOT,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::{HSTRING, PCWSTR};

/// Keeps the extension, which Windows uses to recognise virtual disks.
pub fn temporary(path: &Path) -> PathBuf {
    let mut name = OsString::from("new-");
    name.push(path.file_name().unwrap_or_default());
    path.with_file_name(name)
}

/// Puts a finished temporary file in its place, over an older one.
pub fn put(from: &Path, to: &Path) -> Result<()> {
    let show = || format!("Could not write {}", to.display());
    OpenOptions::new()
        .write(true)
        .open(from)
        .and_then(|f| f.sync_all())
        .with_context(show)?;
    set_read_only(to, false)?;
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), flags) }.with_context(show)?;
    flush_volume(to)
}

pub fn write_safely(path: &Path, bytes: &[u8]) -> Result<()> {
    let new = temporary(path);
    File::create(&new)
        .and_then(|mut f| f.write_all(bytes))
        .with_context(|| format!("Could not write {}", new.display()))?;
    put(&new, path)
}

pub fn copy_safely(from: &Path, to: &Path) -> Result<()> {
    let new = temporary(to);
    delete(&new)?;
    fs::copy(from, &new).with_context(|| format!("Could not copy {}", from.display()))?;
    set_read_only(&new, false)?;
    put(&new, to)
}

/// Renames and deletes are only certain to be on the disk after this. Boot settings live on another
/// volume, so without it they could name a file that a power cut undid.
pub fn flush_volume(path: &Path) -> Result<()> {
    let Some(Component::Prefix(drive)) = path.components().next() else {
        bail!("No drive letter in {}", path.display());
    };
    let drive = drive.as_os_str().to_string_lossy();
    flush_device(&drive)
}

/// `volume` is `C:`, `\\?\Volume{...}` or `\Device\HarddiskVolume1`.
pub fn flush_device(volume: &str) -> Result<()> {
    let device = if volume.starts_with(r"\\") {
        volume.to_string()
    } else if volume.starts_with('\\') {
        format!(r"\\?\GLOBALROOT{volume}")
    } else {
        format!(r"\\.\{volume}")
    };
    OpenOptions::new()
        .write(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .open(&device)
        .and_then(|f| f.sync_all())
        .with_context(|| format!("Could not flush {device}"))
}

/// Does nothing when the file is not there.
pub fn set_read_only(path: &Path, on: bool) -> Result<()> {
    let result = fs::metadata(path).and_then(|m| {
        let mut permissions = m.permissions();
        if permissions.readonly() == on {
            return Ok(());
        }
        permissions.set_readonly(on);
        fs::set_permissions(path, permissions)
    });
    ignore_missing(result)
        .with_context(|| format!("Could not change the attributes of {}", path.display()))
}

/// Succeeds when the file is already gone.
pub fn delete(path: &Path) -> Result<()> {
    set_read_only(path, false)?;
    ignore_missing(fs::remove_file(path))
        .with_context(|| format!("Could not delete {}", path.display()))
}

fn ignore_missing(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Deletes a program that may be running: a running file can be moved but not deleted.
pub fn delete_program(path: &Path) -> Result<()> {
    if delete(path).is_ok() {
        return Ok(());
    }
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = PathBuf::from(format!(r"{windows}\Temp\{}-old-{name}", std::process::id()));
    fs::rename(path, &aside).with_context(|| format!("Could not remove {}", path.display()))?;
    // If this fails, a leftover stays in a temporary folder.
    let _ = unsafe {
        MoveFileExW(
            &HSTRING::from(aside.as_path()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    };
    Ok(())
}

/// Size of all files in a folder. Skips links and anything unreadable.
pub fn folder_size(path: &Path) -> u64 {
    const REPARSE_POINT: u32 = 0x400;
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok().map(|m| (e, m)))
        .filter(|(_, m)| m.file_attributes() & REPARSE_POINT == 0)
        .map(|(e, m)| {
            if m.is_dir() {
                folder_size(&e.path())
            } else {
                m.len()
            }
        })
        .sum()
}
