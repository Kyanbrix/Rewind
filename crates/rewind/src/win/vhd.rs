//! Virtual disk files.

use super::{disk, files, native};
use crate::vhdx;
use anyhow::{Context, Result, bail};
use std::fs::{self, File};
use std::path::Path;
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::Vhd::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

const VHDX: VIRTUAL_STORAGE_TYPE = VIRTUAL_STORAGE_TYPE {
    DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
    VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};

/// Creates an empty child of `parent`, over an older file. Nothing may be running from `parent`.
pub fn create_child(path: &Path, parent: &Path) -> Result<()> {
    let new = files::temporary(path);
    files::delete(&new)?;
    let parent_name = HSTRING::from(parent);
    let parameters = CREATE_VIRTUAL_DISK_PARAMETERS {
        Version: CREATE_VIRTUAL_DISK_VERSION_2,
        Anonymous: CREATE_VIRTUAL_DISK_PARAMETERS_0 {
            Version2: CREATE_VIRTUAL_DISK_PARAMETERS_0_1 {
                SectorSizeInBytes: 512,
                ParentPath: PCWSTR(parent_name.as_ptr()),
                ParentVirtualStorageType: VHDX,
                ..Default::default()
            },
        },
    };
    let mut handle = HANDLE::default();
    let result = unsafe {
        CreateVirtualDisk(
            &VHDX,
            &HSTRING::from(new.as_path()),
            VIRTUAL_DISK_ACCESS_NONE,
            None,
            CREATE_VIRTUAL_DISK_FLAG_NONE,
            0,
            &parameters,
            None,
            &mut handle,
        )
    };
    result
        .ok()
        .with_context(|| format!("Could not create a child disk of {}", parent.display()))?;
    unsafe { CloseHandle(handle) }?;
    check_parent(&new, parent)?;
    files::put(&new, path)
}

/// Copies an empty child of `parent`.
pub fn copy_child(from: &Path, to: &Path, parent: &Path) -> Result<()> {
    files::copy_safely(from, to)?;
    check_parent(to, parent)
}

/// Fails unless Windows can start from a child of `parent`.
pub fn check_parent(child: &Path, parent: &Path) -> Result<()> {
    let show = || format!("Could not use {}", child.display());
    if child.parent() != parent.parent() {
        bail!("{} is not next to {}", child.display(), parent.display());
    }
    let name = parent.file_name().unwrap_or_default().to_string_lossy();
    let mut disk = File::open(child).with_context(show)?;
    vhdx::check_parent(&mut disk, &name).with_context(show)
}

/// Creates an empty NTFS disk of at most `size_mb`. The path needs a drive letter, because
/// diskpart does not know volumes without one.
pub fn create_base(path: &Path, size_mb: u64) -> Result<()> {
    let folder = path.parent().context("The new disk has no folder")?;
    let new = files::temporary(path);
    if new.exists() {
        // Still open if an earlier try was stopped.
        close_file(&new);
        files::delete(&new)?;
    }
    let file = format!("\"{}\"", new.display());
    let made = diskpart(
        folder,
        &[
            format!("create vdisk file={file} maximum={size_mb} type=expandable"),
            "attach vdisk".into(),
            "convert gpt".into(),
            "create partition primary".into(),
            "format quick fs=ntfs".into(),
        ],
    );
    let closed = detach(&new, folder);
    made?;
    closed?;
    files::put(&new, path)
}

/// An open virtual disk and its volume, without a letter. Closed when dropped.
pub struct Mounted {
    handle: HANDLE,
    /// `\\?\Volume{...}\`
    pub volume: String,
}

impl Mounted {
    pub fn open(file: &Path) -> Result<Mounted> {
        Self::attach(file, ATTACH_VIRTUAL_DISK_FLAG_NONE)
    }

    /// Stays open until Windows stops, also without this program. Returns the volume.
    pub fn open_for_good(file: &Path) -> Result<String> {
        let result = Self::attach(file, ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME);
        if result.is_err() {
            close_file(file);
        }
        Ok(result?.volume.clone())
    }

    fn attach(file: &Path, flags: ATTACH_VIRTUAL_DISK_FLAG) -> Result<Mounted> {
        let mut disk = Mounted {
            handle: open(file, VIRTUAL_DISK_ACCESS_ATTACH_RW)?,
            volume: String::new(),
        };
        disk.volume = disk
            .find_volume(flags | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER)
            .with_context(|| format!("Could not open {}", file.display()))?;
        Ok(disk)
    }

    fn find_volume(&self, flags: ATTACH_VIRTUAL_DISK_FLAG) -> Result<String> {
        unsafe { AttachVirtualDisk(self.handle, None, flags, 0, None, None) }.ok()?;
        let mut buffer = [0u16; 260];
        let mut size = size_of_val(&buffer) as u32;
        let path = PWSTR(buffer.as_mut_ptr());
        unsafe { GetVirtualDiskPhysicalPath(self.handle, &mut size, path) }.ok()?;
        // \\.\PhysicalDrive3
        let path = unsafe { path.to_string() }?;
        let number = path.trim_start_matches(|c: char| !c.is_ascii_digit());
        let number = number
            .parse()
            .with_context(|| format!("Unexpected name of a disk: {path}"))?;
        for _ in 0..300 {
            if let Some(volume) = disk::volume_on_disk(number) {
                // Windows can remember a letter for it.
                disk::hide(&volume)?;
                return Ok(volume);
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("Windows did not find the files in it")
    }

    pub fn root(&self) -> &Path {
        Path::new(&self.volume)
    }

    /// Makes sure that everything is in the file before it closes.
    pub fn close(self) -> Result<()> {
        files::flush_volume(self.root())
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        // This also closes the disk, unless it was opened for good.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn open(file: &Path, access: VIRTUAL_DISK_ACCESS_MASK) -> Result<HANDLE> {
    let mut handle = HANDLE::default();
    let access = access | VIRTUAL_DISK_ACCESS_GET_INFO | VIRTUAL_DISK_ACCESS_DETACH;
    let (name, flags) = (HSTRING::from(file), OPEN_VIRTUAL_DISK_FLAG_NONE);
    unsafe { OpenVirtualDisk(&VHDX, &name, access, flags, None, &mut handle) }
        .ok()
        .with_context(|| format!("Could not open {}", file.display()))?;
    Ok(handle)
}

/// Closes a disk that was left open. Does nothing if it is closed or missing.
pub fn close_file(file: &Path) {
    if let Ok(handle) = open(file, VIRTUAL_DISK_ACCESS_NONE) {
        unsafe {
            let _ = DetachVirtualDisk(handle, DETACH_VIRTUAL_DISK_FLAG_NONE, 0);
            let _ = CloseHandle(handle);
        }
    }
}

/// Runs diskpart. Its script goes into the Rewind folder, where only administrators can change it.
fn diskpart(folder: &Path, lines: &[String]) -> Result<()> {
    let script = folder.join("diskpart.txt");
    fs::write(&script, lines.join("\r\n")).context("Could not write the diskpart script")?;
    let result = native("diskpart.exe", &["/s", &script.to_string_lossy()]);
    files::delete(&script)?;
    result.map(drop)
}

/// A new base disk that is open under a drive letter. Closed when dropped.
pub struct Attached<'a> {
    file: &'a Path,
    folder: &'a Path,
    open: bool,
}

impl<'a> Attached<'a> {
    pub fn create(file: &'a Path, folder: &'a Path, size_gb: u32, letter: &str) -> Result<Self> {
        let disk = Attached {
            file,
            folder,
            open: true,
        };
        let size_mb = u64::from(size_gb) * 1024;
        diskpart(
            folder,
            &[
                format!(
                    "create vdisk file=\"{}\" maximum={size_mb} type=expandable",
                    file.display()
                ),
                "attach vdisk".into(),
                "create partition primary".into(),
                "format quick fs=ntfs label=Rewind".into(),
                format!("assign letter={}", letter.trim_end_matches(':')),
            ],
        )?;
        Ok(disk)
    }

    pub fn close(mut self) -> Result<()> {
        self.open = false;
        detach(self.file, self.folder)
    }
}

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = detach(self.file, self.folder);
        }
    }
}

pub fn detach(file: &Path, folder: &Path) -> Result<()> {
    diskpart(
        folder,
        &[
            format!("select vdisk file=\"{}\"", file.display()),
            "detach vdisk".into(),
        ],
    )
}
