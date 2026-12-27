//! What Windows says about its page file. Works for every account.

use super::{disk, registry, system_drive};
use crate::page_file::{self, Range};
use anyhow::{Context, Result};
use rewind_core::types::Booted;
use std::ffi::c_void;
use std::path::Path;
use windows::Win32::System::ProcessStatus::{ENUM_PAGE_FILE_INFORMATION, K32EnumPageFilesW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::{BOOL, PCWSTR};

const PAGE: u64 = 4096;

fn memory() -> Result<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }
        .context("Could not read the size of the memory")?;
    Ok(status.ullTotalPhys)
}

/// Drive and size of each page file in use.
fn in_use() -> Result<Vec<(char, u64)>> {
    unsafe extern "system" fn add(
        found: *mut c_void,
        info: *mut ENUM_PAGE_FILE_INFORMATION,
        name: PCWSTR,
    ) -> BOOL {
        let (found, info) = unsafe { (&mut *found.cast::<Vec<(char, u64)>>(), &*info) };
        let name = String::from_utf16_lossy(unsafe { name.as_wide() }).to_uppercase();
        // Not the small swapfile.sys for apps of the Store.
        if let Some(drive) = name.strip_suffix(r":\PAGEFILE.SYS")
            && let Some(letter) = drive.chars().last()
        {
            found.push((letter, info.TotalSize as u64 * PAGE));
        }
        true.into()
    }
    let mut found = Vec::new();
    unsafe { K32EnumPageFilesW(Some(add), (&raw mut found).cast()) }
        .ok()
        .context("Could not read the size of the page file")?;
    Ok(found)
}

fn letter_of(drive: &str) -> char {
    drive.chars().next().unwrap_or('C').to_ascii_uppercase()
}

/// For the copy of this original Windows.
pub fn for_copy(drive: &str) -> Result<Range> {
    let settings = registry::page_file_settings();
    Ok(page_file::for_copy(&settings, letter_of(drive), memory()?))
}

/// How much more of the real disk the page file can take, in this start or a later one. `folder` is
/// on the real disk.
pub fn can_grow(folder: &Path, booted: Booted) -> Result<u64> {
    if booted == Booted::Original {
        let drive = letter_of(&system_drive());
        let now = in_use()?.into_iter().filter(|(letter, _)| *letter == drive);
        let now: u64 = now.map(|(_, size)| size).sum();
        return Ok(for_copy(&system_drive())?.max.saturating_sub(now));
    }
    let real = disk::volume_of(folder)?;
    // While customers use the PC, the letter of the real disk stands for nothing.
    let is_on_disk = |letter: char| {
        disk::volume_name(&format!("{letter}:")).map_or(true, |volume| volume == real)
    };
    let size = disk::space(folder)?.1;
    let settings = registry::page_file_settings();
    let most = page_file::limit(&settings, is_on_disk, memory()?, size);
    let now = in_use()?
        .into_iter()
        .filter(|(letter, _)| is_on_disk(*letter));
    Ok(most.saturating_sub(now.map(|(_, size)| size).sum()))
}

/// What to tell the owner if Windows wanted a page file and has none.
pub fn missing(booted: Booted) -> Option<String> {
    let wanted = !registry::page_file_settings().is_empty();
    if !wanted || !in_use().is_ok_and(|files| files.is_empty()) {
        return None;
    }
    let help = match booted {
        Booted::Original => return None,
        Booted::Session(_) => "Thaw this PC and freeze it again.",
        Booted::Layer(_) => "It is back after the next restart.",
    };
    Some(format!(
        "This PC runs without a page file, so big games can close by themselves. {help}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once in each start of a session or a thawed Windows, after the service has finished.
    #[test]
    #[ignore = "only for a Windows that runs from Rewind"]
    fn the_real_disk_has_its_letter_at_the_next_start() {
        let root = registry::running("Folder").expect("the service has not finished");
        let from = registry::running("BootedFrom").unwrap();
        let booted = crate::names::booted_from(&from).unwrap();
        let volume = disk::volume_of(Path::new(&root)).unwrap();
        let settings = registry::page_file_settings();
        println!("{from}, {volume}, wants {settings:?}, has {:?}", in_use());
        println!("Can grow by {:?}", can_grow(Path::new(&root), booted));

        let shown = disk::shown_at(&volume).unwrap();
        assert_eq!(
            shown.is_empty(),
            matches!(booted, Booted::Session(_)),
            "{shown:?}"
        );
        let letter = registry::wanted_letter(&volume).unwrap();
        let wanted = page_file::letter(&settings).map(|letter| format!("{letter}:"));
        assert!(
            letter.is_some() && (wanted.is_none() || letter == wanted),
            "{letter:?}"
        );
        // Fails if the value is missing, belongs to another drive, or is refused.
        assert!(registry::has_letter(&volume, &letter.unwrap()));
        assert_eq!(missing(booted), None, "at this start");
    }

    #[test]
    fn windows_answers() {
        let files = in_use().unwrap();
        println!("{} MB, {files:?}", memory().unwrap() >> 20);
        assert!(memory().unwrap() > 1 << 30);
        assert!(files.iter().all(|(drive, _)| drive.is_ascii_uppercase()));
    }
}
