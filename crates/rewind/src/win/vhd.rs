//! Virtual disk files.

use super::{disk, files, log, native, step};
use crate::vhdx;
use anyhow::{Context, Result, bail};
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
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
    create_file(
        &new,
        CREATE_VIRTUAL_DISK_PARAMETERS_0_1 {
            SectorSizeInBytes: 512,
            ParentPath: PCWSTR(parent_name.as_ptr()),
            ParentVirtualStorageType: VHDX,
            ..Default::default()
        },
    )
    .with_context(|| format!("Could not create a child disk of {}", parent.display()))?;
    check_parent(&new, parent)?;
    files::put(&new, path)
}

/// Windows writes the type it finds into the first argument, although it is declared constant. With a
/// real constant, which is in read-only memory, that is a crash. Seen on Windows 10 19045.
fn create_file(path: &Path, disk: CREATE_VIRTUAL_DISK_PARAMETERS_0_1) -> Result<()> {
    let parameters = CREATE_VIRTUAL_DISK_PARAMETERS {
        Version: CREATE_VIRTUAL_DISK_VERSION_2,
        Anonymous: CREATE_VIRTUAL_DISK_PARAMETERS_0 { Version2: disk },
    };
    let (mut kind, mut handle) = (VHDX, HANDLE::default());
    unsafe {
        CreateVirtualDisk(
            &raw mut kind,
            &HSTRING::from(path),
            VIRTUAL_DISK_ACCESS_NONE,
            None,
            CREATE_VIRTUAL_DISK_FLAG_NONE,
            0,
            &parameters,
            None,
            &mut handle,
        )
        .ok()?;
        CloseHandle(handle)?;
    }
    Ok(())
}

/// Does with small disks what setup does after the long copy, so that a PC where it fails finds out
/// first.
pub fn try_out(folder: &Path) -> Result<()> {
    let file = |name: &str| folder.join(format!("test-{name}.vhdx"));
    let (layer, template, session) = (file("layer"), file("template"), file("session"));
    let small = CREATE_VIRTUAL_DISK_PARAMETERS_0_1 {
        MaximumSize: 64 << 20,
        SectorSizeInBytes: 512,
        ..Default::default()
    };
    create_file(&layer, small).context("Could not create a virtual disk")?;
    create_child(&template, &layer)?;
    // The second time over an older file.
    for _ in 0..2 {
        copy_child(&template, &session, &layer)?;
    }
    let handle = open(&session, VIRTUAL_DISK_ACCESS_NONE)?;
    unsafe { CloseHandle(handle) }?;
    [layer, template, session]
        .iter()
        .try_for_each(|file| files::delete(file))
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
    /// For the log. `None` if it stays open.
    file: Option<PathBuf>,
    /// `\\?\Volume{...}\`
    pub volume: String,
}

impl Mounted {
    pub fn open(file: &Path) -> Result<Mounted> {
        Self::attach(file, ATTACH_VIRTUAL_DISK_FLAG_NONE)
    }

    /// Stays open until Windows stops, also without this program. Returns the volume.
    pub fn open_for_good(file: &Path) -> Result<String> {
        match Self::attach(file, ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME) {
            Ok(mut disk) => {
                disk.file = None;
                Ok(disk.volume.clone())
            }
            Err(e) => {
                close_file(file);
                Err(e)
            }
        }
    }

    fn attach(file: &Path, flags: ATTACH_VIRTUAL_DISK_FLAG) -> Result<Mounted> {
        let mut disk = Mounted {
            handle: open(file, VIRTUAL_DISK_ACCESS_ATTACH_RW)?,
            file: Some(file.into()),
            volume: String::new(),
        };
        disk.volume = disk
            .connect(flags | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER)
            .and_then(find_volume)
            .with_context(|| format!("Could not open {}", file.display()))?;
        Ok(disk)
    }

    /// Returns the number of the disk.
    fn connect(&self, flags: ATTACH_VIRTUAL_DISK_FLAG) -> Result<u32> {
        unsafe { AttachVirtualDisk(self.handle, None, flags, 0, None, None) }.ok()?;
        let mut buffer = [0u16; 260];
        let mut size = size_of_val(&buffer) as u32;
        let path = PWSTR(buffer.as_mut_ptr());
        unsafe { GetVirtualDiskPhysicalPath(self.handle, &mut size, path) }.ok()?;
        // \\.\PhysicalDrive3
        let path = unsafe { path.to_string() }?;
        let number = path.trim_start_matches(|c: char| !c.is_ascii_digit());
        number
            .parse()
            .with_context(|| format!("Unexpected name of a disk: {path}"))
    }

    pub fn root(&self) -> &Path {
        Path::new(&self.volume)
    }

    /// Makes sure that everything is in the file before it closes.
    pub fn close(self) -> Result<()> {
        files::flush_volume(self.root())
    }
}

fn find_volume(number: u32) -> Result<String> {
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

/// Works in a disk that is a twin of the one Windows runs from. `file` must be of no value: after a
/// failure or a power cut it can have a signature that no Windows starts from.
///
/// Only for a program of its own, see `small`: Windows can need minutes to close a disk.
pub fn change_twin(file: &Path, action: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    step("Small sessions: opening the disk");
    let disk = Mounted {
        handle: open(file, VIRTUAL_DISK_ACCESS_ATTACH_RW)?,
        file: Some(file.into()),
        volume: String::new(),
    };
    let number = disk.connect(ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER)?;
    let own = disk::signature(number)?;
    step("Small sessions: changing the signature");
    disk::use_signature(number, !own)?;
    let volume = find_volume(number)?;
    action(Path::new(&volume))?;
    step("Small sessions: flushing the disk");
    files::flush_device(volume.trim_end_matches('\\'))?;
    step("Small sessions: ending the use of its files");
    disk::dismount(&volume)?;
    step("Small sessions: closing the disk");
    drop(disk);
    wait_until_closed(file)?;
    step("Small sessions: putting the signature back");
    let show = || format!("Could not put the signature back in {}", file.display());
    let mut options = OpenOptions::new();
    let mut closed = options
        .read(true)
        .write(true)
        .open(file)
        .with_context(show)?;
    vhdx::replace_signature(&mut closed, !own, own).with_context(show)?;
    closed.sync_all().with_context(show)
}

/// Windows can need a moment before others may use the file again.
pub fn wait_until_closed(file: &Path) -> Result<()> {
    let mut alone = OpenOptions::new();
    alone.read(true).write(true).share_mode(0);
    for _ in 0..100 {
        if alone.open(file).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    alone
        .open(file)
        .map(drop)
        .with_context(|| format!("{} is still open", file.display()))
}

impl Drop for Mounted {
    fn drop(&mut self) {
        // This also closes the disk, unless it was opened for good.
        let close = || unsafe { CloseHandle(self.handle) };
        let _ = match &self.file {
            Some(file) => timed(file, close),
            None => close(),
        };
    }
}

/// Windows 10 19045 can need 3 minutes to close a disk that it opened a moment ago. The log shows
/// where that happens.
fn timed<T>(file: &Path, close: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = close();
    let (name, time) = (file.display(), start.elapsed().as_secs_f32());
    log::note(&format!("Closing {name} took {time:.1} s"));
    result
}

fn open(file: &Path, access: VIRTUAL_DISK_ACCESS_MASK) -> Result<HANDLE> {
    // Not a constant, for the same reason as in `create_file`.
    let (mut kind, mut handle) = (VHDX, HANDLE::default());
    let access = access | VIRTUAL_DISK_ACCESS_GET_INFO | VIRTUAL_DISK_ACCESS_DETACH;
    let (name, flags) = (HSTRING::from(file), OPEN_VIRTUAL_DISK_FLAG_NONE);
    unsafe { OpenVirtualDisk(&raw mut kind, &name, access, flags, None, &mut handle) }
        .ok()
        .with_context(|| format!("Could not open {}", file.display()))?;
    Ok(handle)
}

/// Closes a disk that was left open. Does nothing if it is closed or missing.
pub fn close_file(file: &Path) {
    if let Ok(handle) = open(file, VIRTUAL_DISK_ACCESS_NONE) {
        timed(file, || unsafe {
            let _ = DetachVirtualDisk(handle, DETACH_VIRTUAL_DISK_FLAG_NONE, 0);
            let _ = CloseHandle(handle);
        });
    }
}

/// Runs diskpart. Its script goes into the Rewind folder, where only administrators can change it.
fn diskpart(folder: &Path, lines: &[String]) -> Result<()> {
    // Two at the same time can fail, and tests run at the same time.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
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
    pub fn create(file: &'a Path, folder: &'a Path, size_mb: u64, letter: &str) -> Result<Self> {
        let disk = Attached {
            file,
            folder,
            open: true,
        };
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
    let script = [
        format!("select vdisk file=\"{}\"", file.display()),
        "detach vdisk".into(),
    ];
    timed(file, || diskpart(folder, &script))
}

#[cfg(test)]
mod closing;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_gets_sessions() {
        let folder = std::env::temp_dir().join(format!("rewind-disks-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        try_out(&folder).unwrap();
        // Fails if anything is left.
        fs::remove_dir(&folder).unwrap();
    }
}
