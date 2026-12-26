//! Volumes and drive letters.

use crate::names::{CONFIG, FOLDER};
use anyhow::{Context, Result, bail};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::{HANDLE, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    DeleteVolumeMountPointW, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    GetVolumeNameForVolumeMountPointW, GetVolumePathNamesForVolumeNameW, QueryDosDeviceW,
    SetVolumeLabelW, SetVolumeMountPointW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DRIVE_LAYOUT_INFORMATION_EX, FSCTL_DISMOUNT_VOLUME, IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
    IOCTL_DISK_GET_PARTITION_INFO_EX, IOCTL_STORAGE_GET_DEVICE_NUMBER,
    IOCTL_STORAGE_QUERY_PROPERTY, PARTITION_INFORMATION_EX, PARTITION_STYLE_GPT,
    PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, STORAGE_DEVICE_NUMBER,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};
use windows::core::HSTRING;

const DRIVE_FIXED: u32 = 3;

fn text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Drive letters in use, such as `C:`.
fn used_letters() -> Vec<String> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask >> i & 1 == 1)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .collect()
}

pub fn fixed_drives() -> Vec<String> {
    let fixed =
        |d: &String| unsafe { GetDriveTypeW(&HSTRING::from(format!(r"{d}\"))) } == DRIVE_FIXED;
    used_letters().into_iter().filter(fixed).collect()
}

/// A free letter from the end of the alphabet, such as `Z:`.
pub fn free_letter() -> Result<String> {
    let used = used_letters();
    (b'G'..=b'Z')
        .rev()
        .map(|c| format!("{}:", c as char))
        .find(|l| !used.contains(l))
        .context("There is no free drive letter")
}

/// What a name such as `C:` stands for: `\Device\HarddiskVolume3`.
fn device_of(name: &str) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let len = unsafe { QueryDosDeviceW(&HSTRING::from(name), Some(&mut buffer)) };
    (len > 0).then(|| text(&buffer))
}

pub fn volumes() -> Result<Vec<String>> {
    struct Search(HANDLE);
    impl Drop for Search {
        fn drop(&mut self) {
            let _ = unsafe { FindVolumeClose(self.0) };
        }
    }
    let mut buffer = [0u16; MAX_PATH as usize];
    let search = Search(unsafe { FindFirstVolumeW(&mut buffer) }?);
    let mut out = vec![text(&buffer)];
    while unsafe { FindNextVolumeW(search.0, &mut buffer) }.is_ok() {
        out.push(text(&buffer));
    }
    Ok(out)
}

/// The drive letter of `\Device\HarddiskVolume3`. Gives it one if it has none.
pub fn letter_for(device: &str) -> Result<String> {
    if let Some(letter) = used_letters()
        .into_iter()
        .find(|l| device_of(l).as_deref() == Some(device))
    {
        return Ok(letter);
    }
    for volume in volumes()? {
        let name = volume.trim_start_matches(r"\\?\").trim_end_matches('\\');
        if device_of(name).as_deref() == Some(device) {
            let letter = free_letter()?;
            unsafe {
                SetVolumeMountPointW(
                    &HSTRING::from(format!(r"{letter}\")),
                    &HSTRING::from(volume),
                )
            }
            .with_context(|| format!("Could not give {device} a drive letter"))?;
            return Ok(letter);
        }
    }
    bail!("The disk that holds Rewind was not found: {device}")
}

/// `\\?\Volume{...}\` for a drive such as `C:`.
pub fn volume_name(drive: &str) -> Result<String> {
    let mut buffer = [0u16; MAX_PATH as usize];
    unsafe { GetVolumeNameForVolumeMountPointW(&HSTRING::from(format!(r"{drive}\")), &mut buffer) }
        .with_context(|| format!("Could not read the volume of {drive}"))?;
    Ok(text(&buffer))
}

/// `\\?\Volume{...}\` that holds a path with or without a drive letter.
pub fn volume_of(path: &Path) -> Result<String> {
    let path = path.to_string_lossy();
    match path.split_once(r"}\") {
        Some((volume, _)) => Ok(format!(r"{volume}}}\")),
        None => volume_name(path.get(..2).context("This path has no drive")?),
    }
}

pub fn file_system(drive: &str) -> Result<String> {
    let mut buffer = [0u16; MAX_PATH as usize];
    let root = HSTRING::from(format!(r"{drive}\"));
    unsafe { GetVolumeInformationW(&root, None, None, None, None, Some(&mut buffer)) }
        .with_context(|| format!("Could not read the file system of {drive}"))?;
    Ok(text(&buffer))
}

/// Free and total bytes of the volume that holds the folder `path`.
pub fn space(path: &Path) -> Result<(u64, u64)> {
    let (mut free, mut total) = (0, 0);
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(path),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .context("Could not read the free space")?;
    Ok((free, total))
}

/// Opens a volume `\\?\Volume{...}\` or a disk `\\.\PhysicalDrive1`. Without rights, which every
/// account may do, it can only be asked what it is.
fn device(path: &str, rights: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    if rights {
        options.read(true).write(true);
    } else {
        options.access_mode(0);
    }
    let path = path.trim_end_matches('\\');
    options
        .open(path)
        .with_context(|| format!("Could not open {path}"))
}

fn ask<T: Default>(device: &File, code: u32, input: &[u8]) -> Result<T> {
    let mut out = T::default();
    let mut count = 0;
    unsafe {
        DeviceIoControl(
            HANDLE(device.as_raw_handle()),
            code,
            (!input.is_empty()).then_some(input.as_ptr().cast()),
            input.len() as u32,
            Some((&raw mut out).cast()),
            size_of::<T>() as u32,
            Some(&mut count),
            None,
        )
    }?;
    Ok(out)
}

/// Number of the disk that holds a volume. Fails for one that spans several disks.
pub fn number(volume: &str) -> Result<u32> {
    let code = IOCTL_STORAGE_GET_DEVICE_NUMBER;
    let found: STORAGE_DEVICE_NUMBER = ask(&device(volume, false)?, code, &[])?;
    Ok(found.DeviceNumber)
}

fn physical(number: u32) -> String {
    format!(r"\\.\PhysicalDrive{number}")
}

fn partition(volume: &str) -> Result<PARTITION_INFORMATION_EX> {
    ask(
        &device(volume, false)?,
        IOCTL_DISK_GET_PARTITION_INFO_EX,
        &[],
    )
}

/// Names a partition in a way that stays the same without its letter and in every version of
/// Windows on this PC.
pub fn identity(volume: &str) -> Result<String> {
    let part = partition(volume)?;
    if part.PartitionStyle == PARTITION_STYLE_GPT {
        let id = unsafe { part.Anonymous.Gpt.PartitionId };
        return Ok(format!("gpt:{id:?}"));
    }
    // Windows wants room for all partitions, and an MBR disk has at most this many letters.
    #[repr(C)]
    struct Layout(DRIVE_LAYOUT_INFORMATION_EX, [PARTITION_INFORMATION_EX; 127]);
    impl Default for Layout {
        fn default() -> Self {
            Layout(
                Default::default(),
                [PARTITION_INFORMATION_EX::default(); 127],
            )
        }
    }
    let disk = device(&physical(number(volume)?), false)?;
    let layout: Box<Layout> = Box::new(ask(&disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[])?);
    let signature = unsafe { layout.0.Anonymous.Mbr.Signature };
    Ok(format!("mbr:{signature:08x}:{}", part.StartingOffset))
}

/// `\\?\Volume{...}\` of what [`identity`] returned, if it is connected.
pub fn find(wanted: &str) -> Option<String> {
    let is_wanted = |v: &String| identity(v).is_ok_and(|i| i == wanted);
    volumes().ok()?.into_iter().find(is_wanted)
}

pub fn volume_on_disk(wanted: u32) -> Option<String> {
    let is_wanted = |v: &String| number(v).is_ok_and(|n| n == wanted);
    volumes().ok()?.into_iter().find(is_wanted)
}

/// Not USB, a memory card, or a virtual disk.
pub fn is_built_in(volume: &str) -> Result<bool> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let size = size_of::<STORAGE_PROPERTY_QUERY>();
    let query = unsafe { std::slice::from_raw_parts((&raw const query).cast::<u8>(), size) };
    let code = IOCTL_STORAGE_QUERY_PROPERTY;
    let found: STORAGE_DEVICE_DESCRIPTOR = ask(&device(volume, false)?, code, query)?;
    let fixed = unsafe { GetDriveTypeW(&HSTRING::from(volume)) } == DRIVE_FIXED;
    // 4 FireWire, 7 USB, 9 network, 12 and 13 memory cards, 14 and 15 virtual.
    let outside = [4, 7, 9, 12, 13, 14, 15].contains(&found.BusType.0);
    Ok(fixed && !outside && !found.RemovableMedia)
}

/// Needs administrator rights. Also true for a volume that is unlocked now, because its first
/// sector on the disk stays encrypted.
pub fn has_bitlocker(volume: &str) -> Result<bool> {
    let start = partition(volume)?.StartingOffset as u64;
    let mut sector = [0; 4096];
    OpenOptions::new()
        .read(true)
        .open(physical(number(volume)?))
        .and_then(|mut disk| {
            disk.seek(SeekFrom::Start(start))?;
            disk.read_exact(&mut sector)
        })
        .context("Could not check for BitLocker")?;
    Ok(&sector[3..11] == b"-FVE-FS-")
}

/// Label and file system of a volume `\\?\Volume{...}\`.
pub fn label(volume: &str) -> Result<(String, String)> {
    let mut label = [0u16; MAX_PATH as usize];
    let mut system = label;
    let (root, out) = (HSTRING::from(volume), Some(&mut system[..]));
    unsafe { GetVolumeInformationW(&root, Some(&mut label), None, None, None, out) }
        .context("Could not read the volume")?;
    Ok((text(&label), text(&system)))
}

pub fn set_label(volume: &str, label: &str) -> Result<()> {
    unsafe { SetVolumeLabelW(&HSTRING::from(volume), &HSTRING::from(label)) }
        .context("Could not name the new disk")
}

/// The letters and folders where a volume is shown, such as `D:\`.
fn shown_at(volume: &str) -> Result<Vec<String>> {
    let mut buffer = vec![0u16; 4096];
    let mut length = 0;
    let name = HSTRING::from(volume);
    unsafe { GetVolumePathNamesForVolumeNameW(&name, Some(&mut buffer), &mut length) }
        .context("Could not read where a drive is shown")?;
    let names = buffer[..length as usize].split(|&c| c == 0);
    let names = names.filter(|name| !name.is_empty());
    Ok(names.map(String::from_utf16_lossy).collect())
}

/// Takes the letter from a volume, and removes it from every folder where it is mounted.
pub fn hide(volume: &str) -> Result<()> {
    for place in shown_at(volume)? {
        unsafe { DeleteVolumeMountPointW(&HSTRING::from(&place)) }
            .with_context(|| format!("Could not take {place} from its drive"))?;
    }
    let left = shown_at(volume)?;
    if !left.is_empty() {
        bail!("Windows still shows the drive at {}", left.join(", "));
    }
    Ok(())
}

/// Shows a volume at a letter. Another drive that took the letter gets a free one.
pub fn show(volume: &str, letter: char) -> Result<()> {
    let drive = format!("{letter}:");
    match volume_name(&drive) {
        Ok(now) if now == volume => return Ok(()),
        Ok(other) => {
            // Its letter is in use by whoever calls this.
            if Path::new(&other).join(FOLDER).join(CONFIG).exists() {
                bail!("The disk that holds Rewind has the letter {drive}");
            }
            let free = free_letter()?;
            hide(&other)?;
            mount(&other, &free)?;
        }
        Err(_) => {}
    }
    hide(volume)?;
    mount(volume, &drive)
}

fn mount(volume: &str, drive: &str) -> Result<()> {
    let root = HSTRING::from(format!(r"{drive}\"));
    unsafe { SetVolumeMountPointW(&root, &HSTRING::from(volume)) }
        .with_context(|| format!("Could not give a drive the letter {drive}"))
}

/// Ends every use of the files on a volume. Windows opens it again when somebody asks for it.
pub fn dismount(volume: &str) -> Result<()> {
    let device = device(volume, true)?;
    let handle = HANDLE(device.as_raw_handle());
    let mut count = 0;
    let code = FSCTL_DISMOUNT_VOLUME;
    unsafe { DeviceIoControl(handle, code, None, 0, None, 0, Some(&mut count), None) }
        .context("Could not end the use of the drive")
}
