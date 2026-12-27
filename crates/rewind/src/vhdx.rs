//! Reads where a child disk looks for its parent. The Windows boot manager only finds a parent in
//! the same folder, and starts another Windows without a message if it is anywhere else.
//! Also changes the signature in a disk that is closed, and finds out how much of a file is in use.

use anyhow::{Context, Result, bail, ensure};
use rewind_core::store::parent_beside;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

const REGION_TABLE: u64 = 192 * 1024;
const METADATA: [u8; 16] = [
    0x06, 0xa2, 0x7c, 0x8b, 0x90, 0x47, 0x9a, 0x4b, 0xb8, 0xfe, 0x57, 0x5f, 0x05, 0x0f, 0x88, 0x6e,
];
const BLOCKS: [u8; 16] = [
    0x66, 0x77, 0xc2, 0x2d, 0x23, 0xf6, 0x00, 0x42, 0x9d, 0x64, 0x11, 0x5e, 0x9b, 0xfd, 0x4a, 0x08,
];
/// There are two, and the one with the higher number counts.
const HEADERS: [u64; 2] = [64 * 1024, 128 * 1024];
/// Where an MBR keeps the signature of its disk.
pub const SIGNATURE: Range<usize> = 0x1b8..0x1bc;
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

/// Changes the signature in the first sector. The sector must be in this file and not only in its
/// parent, which is certain once the signature was changed through Windows.
pub fn replace_signature(disk: &mut (impl Read + Write + Seek), from: u32, to: u32) -> Result<()> {
    // Windows would write the changes in the log again, over this one.
    ensure!(!has_open_log(disk)?, "The disk was not closed properly");

    let blocks = region(disk, &BLOCKS)?;
    let block = u64_at(&read(disk, blocks, 8)?, 0)?;
    ensure!(
        matches!(block & 7, 6 | 7),
        "The first sector is not in this file"
    );
    // The place is in MB, from bit 20 on.
    let start = block >> 20 << 20;
    let sector = read(disk, start, 512)?;
    ensure!(
        sector[510..] == [0x55, 0xaa] && u32_at(&sector, SIGNATURE.start)? == from,
        "The first sector is not the expected one"
    );
    let at = start + SIGNATURE.start as u64;
    disk.seek(SeekFrom::Start(at))?;
    disk.write_all(&to.to_le_bytes())?;
    disk.flush()?;
    ensure!(u32_at(&read(disk, at, 4)?, 0)? == to, "It was not written");
    Ok(())
}

/// Whether the newest header names a log. Not after anything has opened the disk again.
pub fn has_open_log(disk: &mut (impl Read + Seek)) -> Result<bool> {
    let mut newest = None;
    for at in HEADERS {
        let header = read(disk, at, 80)?;
        let number = u64_at(&header, 8)?;
        if header.starts_with(b"head") && newest.as_ref().is_none_or(|(n, _)| number > *n) {
            newest = Some((number, header));
        }
    }
    let (_, header) = newest.context("This is not a virtual disk")?;
    Ok(header[48..64] != [0; 16])
}

/// Windows gives back the unused end of a file only when it closes the disk it runs from. Then a few
/// MB are left: 2 in the VM, and 39786 after a power cut.
pub const MUCH: u64 = 1 << 30;

/// How many bytes at the end of a file of `size` bytes hold nothing, up to one block too many.
pub fn unused_end(disk: &mut (impl Read + Seek), size: u64) -> Result<u64> {
    let (start, length) = region_and_size(disk, &BLOCKS)?;
    ensure!(length <= 64 << 20, "The disk is damaged");
    let table = read(disk, start, length as usize)?;
    let last = table
        .as_chunks::<8>()
        .0
        .iter()
        .map(|entry| u64::from_le_bytes(*entry))
        .filter(|entry| matches!(entry & 7, 6 | 7))
        .map(|entry| entry >> 20 << 20)
        .max()
        .unwrap_or(0);
    Ok(size.saturating_sub(last.max(start + u64::from(length))))
}

/// Where a part of the file starts.
fn region(disk: &mut (impl Read + Seek), id: &[u8]) -> Result<u64> {
    Ok(region_and_size(disk, id)?.0)
}

fn region_and_size(disk: &mut (impl Read + Seek), id: &[u8]) -> Result<(u64, u32)> {
    let regions = read(disk, REGION_TABLE, TABLE)?;
    ensure!(regions.starts_with(b"regi"), "This is not a virtual disk");
    let entry = entry(&regions, 16, u32_at(&regions, 8)?, id)?;
    Ok((u64_at(entry, 16)?, u32_at(entry, 24)?))
}

fn relative_parent(disk: &mut (impl Read + Seek)) -> Result<String> {
    let start = region(disk, &METADATA)?;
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

fn u64_at(bytes: &[u8], at: usize) -> Result<u64> {
    let part = bytes.get(at..at + 8).context("The disk is damaged")?;
    Ok(u64::from_le_bytes(part.try_into()?))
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

    /// A closed disk with an MBR. `headers` are the numbers of both, and whether they name a log.
    fn closed(headers: [(u64, bool); 2], state: u64) -> Vec<u8> {
        let mut disk = vec![0; 3 * START];
        let mut put = |at: usize, bytes: &[u8]| disk[at..at + bytes.len()].copy_from_slice(bytes);
        for (at, (number, has_log)) in HEADERS.into_iter().zip(headers) {
            put(at as usize, b"head");
            put(at as usize + 8, &number.to_le_bytes());
            put(at as usize + 48, &[u8::from(has_log); 16]);
        }
        let regions = REGION_TABLE as usize;
        put(regions, b"regi");
        put(regions + 8, &1u32.to_le_bytes());
        put(regions + 16, &BLOCKS);
        put(regions + 32, &(START as u64).to_le_bytes());
        put(regions + 40, &(1u32 << 20).to_le_bytes());
        put(START, &(2 << 20 | state).to_le_bytes());
        put(2 * START + SIGNATURE.start, &7u32.to_le_bytes());
        put(2 * START + 510, &[0x55, 0xaa]);
        disk
    }

    #[test]
    fn finds_what_a_file_does_not_use() {
        let unused = |disk: &[u8], size: u64| unused_end(&mut Cursor::new(disk), size << 20);
        let mut disk = closed([(5, false), (4, false)], 7);
        // One block, in the third MB.
        assert_eq!(unused(&disk, 3).unwrap(), 1 << 20);
        assert_eq!(unused(&disk, 40 << 10).unwrap(), ((40 << 10) - 2) << 20);
        // A later block counts, wherever it is in the table. A place without data in it does not.
        disk[START + 800..][..8].copy_from_slice(&(9u64 << 20 | 6).to_le_bytes());
        disk[START + 808..][..8].copy_from_slice(&(20u64 << 20 | 3).to_le_bytes());
        assert_eq!(unused(&disk, 30).unwrap(), 21 << 20);
        assert_eq!(unused(&disk, 5).unwrap(), 0);
        assert!(unused(&disk[..START + 100], 30).is_err());
        assert!(unused(&[0xff; 3 * START], 30).is_err());
    }

    #[test]
    fn only_the_signature_changes() {
        for (headers, state) in [([(5, false), (4, true)], 7), ([(8, true), (9, false)], 6)] {
            let before = closed(headers, state);
            let mut disk = Cursor::new(before.clone());
            replace_signature(&mut disk, 7, !7).unwrap();
            let after = disk.into_inner();
            let changed: Vec<_> = (0..before.len())
                .filter(|&i| before[i] != after[i])
                .collect();
            let place = 2 * START + SIGNATURE.start;
            assert_eq!(changed, [place, place + 1, place + 2, place + 3]);
        }
    }

    #[test]
    fn a_disk_that_is_not_as_expected_stays_as_it_is() {
        let good = [(5, false), (4, false)];
        for (disk, from) in [
            (closed(good, 7), 8),
            // Only in the parent.
            (closed(good, 0), 7),
            // The newer header names a log.
            (closed([(5, true), (4, false)], 7), 7),
            (closed(good, 7)[..2 * START].to_vec(), 7),
            (vec![0; 3 * START], 7),
            (vec![0xff; 3 * START], 7),
        ] {
            let mut file = Cursor::new(disk.clone());
            assert!(replace_signature(&mut file, from, 1).is_err());
            assert!(file.into_inner() == disk);
        }
    }
}
