//! Reads where a child disk looks for its parent. The Windows boot manager only finds a parent in
//! the same folder, and starts another Windows without a message if it is anywhere else.

use anyhow::{Context, Result, bail, ensure};
use rewind_core::store::parent_beside;
use std::io::{Read, Seek, SeekFrom};

const REGION_TABLE: u64 = 192 * 1024;
const METADATA: [u8; 16] = [
    0x06, 0xa2, 0x7c, 0x8b, 0x90, 0x47, 0x9a, 0x4b, 0xb8, 0xfe, 0x57, 0x5f, 0x05, 0x0f, 0x88, 0x6e,
];
const PARENT_LOCATOR: [u8; 16] = [
    0x2d, 0x5f, 0xd3, 0xa8, 0x0b, 0xb3, 0x4d, 0x45, 0xab, 0xf7, 0xd3, 0xd8, 0x48, 0x34, 0xab, 0x0c,
];
/// Tables have at most 2047 entries of 32 bytes. This also limits what a damaged file can ask for.
const TABLE: usize = 64 * 1024;

/// Fails unless the disk looks for its parent under this name in its own folder.
pub fn check_parent(disk: &mut (impl Read + Seek), parent: &str) -> Result<()> {
    let stored = relative_parent(disk)?;
    ensure!(
        parent_beside(&stored).is_some_and(|name| name.eq_ignore_ascii_case(parent)),
        "This disk looks for its parent at \"{stored}\" and not at {parent} next to it, so the PC could not start from it"
    );
    Ok(())
}

fn relative_parent(disk: &mut (impl Read + Seek)) -> Result<String> {
    let regions = read(disk, REGION_TABLE, TABLE)?;
    ensure!(regions.starts_with(b"regi"), "This is not a virtual disk");
    let region = entry(&regions, 16, u32_at(&regions, 8)?, &METADATA)?;
    let start = u64::from_le_bytes(region[16..24].try_into()?);
    let table = read(disk, start, TABLE)?;
    ensure!(table.starts_with(b"metadata"), "The disk is damaged");
    let count = u32::from(u16_at(&table, 10)?);
    let item = entry(&table, 32, count, &PARENT_LOCATOR).context("This disk has no parent")?;
    let (offset, size) = (u32_at(item, 16)?, u32_at(item, 20)? as usize);
    ensure!(size <= 1 << 20, "The disk is damaged");
    let at = start.checked_add(offset.into());
    let locator = read(disk, at.context("The disk is damaged")?, size)?;

    let text = |at: u32, size: u16| -> Result<String> {
        let at = at as usize;
        let bytes = locator.get(at..at + usize::from(size));
        let bytes = bytes.context("The disk is damaged")?.as_chunks().0;
        let units: Vec<_> = bytes.iter().map(|c| u16::from_le_bytes(*c)).collect();
        Ok(String::from_utf16_lossy(&units))
    };
    for at in (20..).step_by(12).take(u16_at(&locator, 18)?.into()) {
        let key = text(u32_at(&locator, at)?, u16_at(&locator, at + 8)?)?;
        if key == "relative_path" {
            return text(u32_at(&locator, at + 4)?, u16_at(&locator, at + 10)?);
        }
    }
    bail!("This disk does not say where its parent is")
}

/// The 32 bytes that start with `id`. The entries begin at `start`.
fn entry<'a>(table: &'a [u8], start: usize, count: u32, id: &[u8]) -> Result<&'a [u8]> {
    let (entries, _) = table[start..].as_chunks::<32>();
    let mut entries = entries.iter().take(count as usize);
    entries
        .find(|e| e.starts_with(id))
        .map(|e| &e[..])
        .context("The disk is damaged")
}

fn read(disk: &mut (impl Read + Seek), at: u64, size: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; size];
    disk.seek(SeekFrom::Start(at))?;
    disk.read_exact(&mut bytes)
        .context("The virtual disk is cut off")?;
    Ok(bytes)
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    let part = bytes.get(at..at + 2).context("The disk is damaged")?;
    Ok(u16::from_le_bytes(part.try_into()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let part = bytes.get(at..at + 4).context("The disk is damaged")?;
    Ok(u32::from_le_bytes(part.try_into()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const START: usize = 1 << 20;

    /// The parts of a child disk that are read, as the VHDX format describes them.
    fn child(texts: &[(&str, &str)]) -> Vec<u8> {
        let mut disk = vec![0; START + 2 * TABLE];
        let mut put = |at: usize, bytes: &[u8]| disk[at..at + bytes.len()].copy_from_slice(bytes);
        let regions = REGION_TABLE as usize;
        put(regions, b"regi");
        put(regions + 8, &2u32.to_le_bytes());
        put(regions + 48, &METADATA);
        put(regions + 64, &(START as u64).to_le_bytes());
        put(START, b"metadata");
        put(START + 10, &2u16.to_le_bytes());
        put(START + 64, &PARENT_LOCATOR);
        put(START + 80, &(TABLE as u32).to_le_bytes());

        let mut locator = vec![0; 20 + 12 * texts.len()];
        locator[18] = texts.len() as u8;
        for (n, (key, value)) in texts.iter().enumerate() {
            for (field, text) in [key, value].into_iter().enumerate() {
                let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let (at, end) = (20 + 12 * n, locator.len() as u32);
                locator[at + 4 * field..][..4].copy_from_slice(&end.to_le_bytes());
                locator[at + 8 + 2 * field..][..2]
                    .copy_from_slice(&(bytes.len() as u16).to_le_bytes());
                locator.extend(bytes);
            }
        }
        put(START + 84, &(locator.len() as u32).to_le_bytes());
        put(START + TABLE, &locator);
        disk
    }

    fn check(relative: &str) -> Result<()> {
        let disk = child(&[
            ("parent_linkage", "{1}"),
            ("relative_path", relative),
            ("absolute_win32_path", r"\\?\C:\Rewind\disks\layer-0.vhdx"),
        ]);
        check_parent(&mut Cursor::new(disk), "layer-0.vhdx")
    }

    #[test]
    fn a_parent_in_the_same_folder_is_fine() {
        check(r".\layer-0.vhdx").unwrap();
        check("Layer-0.VHDX").unwrap();
    }

    #[test]
    fn any_other_parent_is_refused() {
        for path in [
            r"..\layers\0.vhdx",
            r"..\layer-0.vhdx",
            r".\old\layer-0.vhdx",
            r".\layer-1.vhdx",
            r"C:\Rewind\disks\layer-0.vhdx",
            "",
        ] {
            let error = check(path).unwrap_err().to_string();
            assert!(error.contains("could not start"), "{path}: {error}");
        }
    }

    #[test]
    fn a_disk_without_a_usable_parent_is_refused() {
        let fails = |disk: &[u8]| check_parent(&mut Cursor::new(disk), "layer-0.vhdx").is_err();
        assert!(fails(&child(&[("parent_linkage", "{1}")])));
        assert!(fails(&[]));
        assert!(fails(&vec![0xff; START]));
        let good = child(&[("relative_path", r".\layer-0.vhdx")]);
        assert!(!fails(&good));
        assert!(fails(&good[..START + TABLE + 10]));
        // No damaged byte in what is read may cause a panic.
        for at in (START..START + 96).chain(START + TABLE..START + TABLE + 40) {
            let mut bad = good.clone();
            bad[at] = 0xff;
            fails(&bad);
        }
    }
}
