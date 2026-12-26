//! Frozen drives other than C:. Their files are in virtual disks on the real volume, which has no
//! letter while one of these disks is shown.

use super::lock::{Lock, Signal};
use super::vhd::{self, Mounted};
use super::{disk, files, is_admin, powershell, registry, system_drive, tree, uninstall};
use anyhow::{Context, Result, bail};
use rewind_core::store::PlacePaths;
use rewind_core::types::{DiskId, DriveFacts, Place, PlaceFacts, Stage, Target};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

/// Folders on a real volume, below `Rewind`, that hold virtual disks with files of the owner.
const HOLDS_FILES: [&str; 2] = ["drive", "folders"];

/// Left free on a volume when files are copied back to it.
const SPARE: u64 = 10 << 30;

/// Where everything of one place is right now.
struct Files {
    letter: char,
    /// The real volume, `\\?\Volume{...}\`.
    volume: String,
    paths: PlacePaths,
    /// Name of a note that the service leaves for this start of Windows.
    note: String,
}

impl Files {
    fn of(place: &Place) -> Result<Files> {
        let Target::Drive(letter) = place.target else {
            bail!("Folders cannot be frozen in this version");
        };
        let volume = disk::find(&place.volume)
            .with_context(|| format!("The disk of {letter}: is not connected"))?;
        Ok(Files {
            letter,
            paths: PlacePaths::new(&volume, place),
            volume,
            note: format!("Place{}", place.id),
        })
    }

    fn root(&self) -> &Path {
        Path::new(&self.volume)
    }

    /// Lists the originals that were copied.
    fn marks(&self) -> PathBuf {
        self.paths.folder().join("copied.list")
    }

    fn snapshot(&self) -> PathBuf {
        self.paths.folder().join("snapshot.txt")
    }

    /// The disk of Rewind that is shown at the letter, and its volume.
    fn shown(&self) -> Option<(PathBuf, String)> {
        let note = registry::running(&self.note)?;
        let (volume, file) = note.split_once('|')?;
        let now = disk::volume_name(&format!("{}:", self.letter)).ok()?;
        (now == volume).then(|| (file.into(), now))
    }

    fn show(&self, file: &Path, prepare: impl FnOnce() -> Result<()>) -> Result<()> {
        disk::hide(&self.volume)?;
        // The boot rules can run twice in one start. Customers may use it by then.
        if self.shown().is_some_and(|(shown, _)| shown == file) {
            return Ok(());
        }
        vhd::close_file(file);
        prepare()?;
        let volume = Mounted::open_for_good(file)?;
        registry::note_running(&self.note, &format!("{volume}|{}", file.display()))?;
        disk::show(&volume, self.letter)
    }

    fn drop_snapshot(&self) -> Result<()> {
        if let Ok(id) = fs::read_to_string(self.snapshot()) {
            // Fails when Windows already cleaned it up.
            let _ = uninstall::remove_snapshot(id.trim());
        }
        files::delete(&self.snapshot())
    }

    /// Runs `copy` on a snapshot, so that nothing changes meanwhile and files in use can be read.
    fn with_snapshot<T>(&self, volume: &str, copy: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        self.drop_snapshot()?;
        let (id, device) = take_snapshot(volume)?;
        files::write_safely(&self.snapshot(), id.as_bytes())?;
        let result = copy(Path::new(&format!(r"{device}\")));
        self.drop_snapshot()?;
        result
    }

    fn copy_and_mark(&self, from: &Path, to: &Path, thorough: bool) -> Result<u64> {
        let new = files::temporary(&self.marks());
        let mut marks = BufWriter::new(File::create(&new)?);
        let bytes = tree::copy(from, to, true, thorough, Some(&mut marks))?;
        marks.flush()?;
        drop(marks);
        files::put(&new, &self.marks())?;
        Ok(bytes)
    }
}

/// Id and device of a new snapshot of a volume such as `D:\` or `\\?\Volume{...}\`.
pub fn take_snapshot(volume: &str) -> Result<(String, String)> {
    let made = powershell(&format!(
        "$m = Invoke-CimMethod -ClassName Win32_ShadowCopy -MethodName Create -Arguments @{{ Volume = '{volume}'; Context = 'ClientAccessible' }}; \
         if ($m.ReturnValue -ne 0) {{ throw \"code $($m.ReturnValue)\" }}; \
         $s = Get-CimInstance Win32_ShadowCopy -Filter \"ID='$($m.ShadowID)'\"; \"$($m.ShadowID)|$($s.DeviceObject)\""
    ))
    .context("Windows could not make a snapshot")?;
    let (id, device) = made
        .split_once('|')
        .with_context(|| format!("Unexpected snapshot answer: {made}"))?;
    Ok((id.into(), device.into()))
}

/// `root` is the folder of Rewind, if there is one.
pub fn drive_facts(letter: char, places: &[Place], root: Option<&Path>) -> Result<DriveFacts> {
    let drive = format!("{letter}:");
    let place = places
        .iter()
        .find(|p| p.target == Target::Drive(letter) && p.stage != Stage::Returned);
    // While a disk of Rewind is shown, the letter is not that of the real volume.
    let volume = match place {
        Some(place) => Files::of(place)?.volume,
        None => disk::volume_name(&drive).with_context(|| format!("There is no drive {drive}"))?,
    };
    let (label, file_system) = disk::label(&volume)?;
    let (free, size) = disk::space(Path::new(&volume))?;
    let built_in = disk::is_built_in(&volume);
    let identity = disk::identity(&volume);
    let bitlocker = disk::has_bitlocker(&volume);
    let is_on = |path: &str| disk::volume_of(Path::new(path)).is_ok_and(|v| v == volume);
    // Inside Rewind, the disk that holds it is not C:.
    let home = root.map_or_else(system_drive, |r| r.to_string_lossy().into_owned());
    let other_reason = if registry::page_files().iter().any(|file| is_on(file)) {
        Some(format!(
            "The page file of Windows is on {drive}. Move it to {} in the advanced system settings and restart the PC first.",
            home.get(..2).unwrap_or_default()
        ))
    } else if identity.is_err() || built_in.is_err() || (bitlocker.is_err() && is_admin()) {
        Some(format!("{drive} is not a simple partition of one disk."))
    } else {
        None
    };
    Ok(DriveFacts {
        letter,
        label,
        volume: identity.unwrap_or_default(),
        size_bytes: size,
        free_bytes: free,
        rewind_bytes: files::folder_size(&Path::new(&volume).join(r"Rewind\drive")),
        fixed: built_in.unwrap_or(true),
        ntfs: file_system == "NTFS",
        // Standard accounts cannot look, so the service left a note.
        bitlocker: bitlocker.unwrap_or_else(|_| {
            registry::running(BITLOCKER).is_some_and(|letters| letters.contains(letter))
        }),
        system: is_on(&system_drive()) || is_on(&home),
        other_reason,
    })
}

/// Facts of every drive that the owner can have a setting for. One that cannot be read is listed
/// with the reason.
pub fn all_drives(places: &[Place], root: Option<&Path>) -> Vec<DriveFacts> {
    let mut letters: Vec<char> = disk::fixed_drives()
        .iter()
        .filter_map(|d| d.chars().next())
        .chain(places.iter().filter_map(|p| match p.target {
            Target::Drive(letter) if p.stage != Stage::Returned => Some(letter),
            _ => None,
        }))
        .collect();
    letters.sort_unstable();
    letters.dedup();
    let listed = |letter| places.iter().any(|p| p.target == Target::Drive(letter));
    letters
        .into_iter()
        .filter_map(|letter| match drive_facts(letter, places, root) {
            Ok(facts) => (!facts.system).then_some(facts),
            // Shown as missing.
            Err(_) if listed(letter) => None,
            Err(e) => Some(DriveFacts {
                letter,
                label: String::new(),
                volume: String::new(),
                size_bytes: 0,
                free_bytes: 0,
                rewind_bytes: 0,
                fixed: true,
                ntfs: true,
                bitlocker: false,
                system: false,
                other_reason: Some(format!("{e:#}.")),
            }),
        })
        .collect()
}

/// Folders with virtual disks of an installation of Rewind, on any volume. They can hold the only
/// copy of files of the owner.
pub fn leftovers() -> Vec<PathBuf> {
    let volumes = disk::volumes().unwrap_or_default();
    let folders = volumes.iter().flat_map(|volume| {
        let rewind = Path::new(volume).join("Rewind");
        HOLDS_FILES.map(|name| rewind.join(name))
    });
    folders.filter(|folder| folder.exists()).collect()
}

const BITLOCKER: &str = "BitLocker";

pub fn note_bitlocker() -> Result<()> {
    let encrypted = |drive: &String| {
        disk::volume_name(drive)
            .and_then(|v| disk::has_bitlocker(&v))
            .unwrap_or(false)
    };
    let drives = disk::fixed_drives().into_iter().filter(encrypted);
    registry::note_running(BITLOCKER, &drives.collect::<String>())
}

pub fn facts(place: &Place) -> Result<PlaceFacts> {
    let files = Files::of(place).ok();
    let files = files.as_ref();
    Ok(PlaceFacts {
        found: files.is_some(),
        attached: files.is_some_and(|f| f.shown().is_some()),
        free_bytes: files.map_or(Ok(0), |f| disk::space(f.root()).map(|s| s.0))?,
    })
}

pub fn hide_originals(place: &Place) -> Result<()> {
    disk::hide(&Files::of(place)?.volume)
}

pub fn show_originals(place: &Place) -> Result<()> {
    let files = Files::of(place)?;
    disk::show(&files.volume, files.letter)
}

pub fn attach(place: &Place, id: DiskId) -> Result<()> {
    let files = Files::of(place)?;
    files.show(&files.paths.disk(id), || Ok(()))
}

pub fn attach_throwaway(place: &Place, id: DiskId) -> Result<()> {
    let files = Files::of(place)?;
    let file = files.paths.throwaway();
    files.show(&file, || vhd::create_child(&file, &files.paths.disk(id)))
}

pub fn create_disk(place: &Place, id: DiskId, parent: DiskId) -> Result<()> {
    let paths = Files::of(place)?.paths;
    vhd::create_child(&paths.disk(id), &paths.disk(parent))
}

pub fn delete_disk(place: &Place, id: DiskId) -> Result<()> {
    let file = Files::of(place)?.paths.disk(id);
    files::delete(&file)?;
    files::flush_volume(&file)
}

pub fn copy_in(place: &Place) -> Result<u64> {
    let files = Files::of(place)?;
    tree::use_backup_rights()?;
    if !tree::make_private(&files.root().join("Rewind"))? {
        bail!(
            "There is a folder named Rewind on {}: that is not from Rewind. Rename it first.",
            files.letter
        );
    }
    fs::create_dir_all(files.paths.folder())?;
    let base = files.paths.disk(0);
    if !base.exists() {
        let (_, size) = disk::space(files.root())?;
        let same = PlacePaths::new(format!(r"{}:\", files.letter), place);
        vhd::create_base(&same.disk(0), (size >> 20) + 1024)?;
    }
    let target = Mounted::open(&base)?;
    let bytes = files.with_snapshot(&files.volume, |from| {
        files.copy_and_mark(from, target.root(), true)
    })?;
    disk::set_label(&target.volume, &disk::label(&files.volume)?.0)?;
    target.close()?;
    Ok(bytes)
}

pub fn catch_up(place: &Place) -> Result<()> {
    let files = Files::of(place)?;
    tree::use_backup_rights()?;
    disk::hide(&files.volume)?;
    disk::dismount(&files.volume)?;
    let target = Mounted::open(&files.paths.disk(0))?;
    let copy = |thorough| files.copy_and_mark(files.root(), target.root(), thorough);
    // The quick way fails when a file with several names was changed.
    copy(false).or_else(|_| copy(true))?;
    target.close()
}

pub fn delete_originals(place: &Place) -> Result<u64> {
    let files = Files::of(place)?;
    tree::use_backup_rights()?;
    let marks = File::open(files.marks()).context("The list of copied files is missing")?;
    tree::delete_marked(files.root(), true, &mut BufReader::new(marks))
}

pub fn check_copy_out(place: &Place, id: DiskId) -> Result<()> {
    let files = Files::of(place)?;
    let (free, size) = match files.shown() {
        Some((_, volume)) => disk::space(Path::new(&volume))?,
        None => disk::space(Mounted::open(&files.paths.disk(id))?.root())?,
    };
    let (needed, there) = (size - free + SPARE, disk::space(files.root())?.0);
    if needed > there {
        bail!(
            "Copying the files of {}: back needs {} GB of free space on it, and there are {} GB.",
            files.letter,
            needed.div_ceil(1 << 30),
            there >> 30
        );
    }
    Ok(())
}

pub fn copy_out(place: &Place, id: DiskId) -> Result<u64> {
    let files = Files::of(place)?;
    tree::use_backup_rights()?;
    let to = files.paths.returning();
    fs::create_dir_all(&to)?;
    let copy = |from: &Path| tree::copy(from, &to, true, true, None);
    let bytes = match files.shown() {
        None => copy(Mounted::open(&files.paths.disk(id))?.root())?,
        Some((file, volume)) if file == files.paths.disk(id) => {
            files.with_snapshot(&volume, copy)?
        }
        Some(_) => bail!("Restart the PC first."),
    };
    files::flush_volume(&to)?;
    Ok(bytes)
}

pub fn catch_up_out(place: &Place, id: DiskId) -> Result<()> {
    let files = Files::of(place)?;
    tree::use_backup_rights()?;
    let from = Mounted::open(&files.paths.disk(id))?;
    let to = files.paths.returning();
    let copy = |thorough| tree::copy(from.root(), &to, true, thorough, None);
    copy(false).or_else(|_| copy(true))?;
    files::flush_volume(&to)
}

pub fn put_back(place: &Place) -> Result<()> {
    let files = Files::of(place)?;
    let from = files.paths.returning();
    if from.exists() {
        // What was copied is in `from`, maybe newer.
        delete_originals(place)?;
        tree::move_into(&from, files.root())?;
        tree::remove(&from)?;
        files::flush_volume(&from)?;
    }
    disk::show(&files.volume, files.letter)
}

pub fn delete_files(place: &Place) -> Result<()> {
    let files = Files::of(place)?;
    let folder = files.paths.folder();
    if !folder.exists() {
        return Ok(());
    }
    if files.paths.returning().exists() || files.paths.originals().exists() {
        bail!(
            "There are files in {} that belong back on the drive",
            folder.display()
        );
    }
    Signal::STOP_COPY.send()?;
    let deleted = Lock::copy().and_then(|_lock| {
        tree::use_backup_rights()?;
        files.drop_snapshot()?;
        tree::remove(folder)?;
        // Stays when there is something else in it.
        let _ = fs::remove_dir(files.root().join("Rewind"));
        files::flush_volume(folder)
    });
    Signal::STOP_COPY.clear()?;
    deleted
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewind_core::status::DriveMode;
    use rewind_core::types::PlaceDisk;

    /// Needs administrator rights and an empty NTFS drive with the label REWINDTEST:
    /// `set REWIND_TEST_DRIVE=E` and `rewind-tests.exe --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore = "changes a real drive"]
    fn the_life_of_a_drive() {
        let letter = std::env::var("REWIND_TEST_DRIVE").unwrap();
        let letter = letter.chars().next().unwrap().to_ascii_uppercase();
        let real = disk::volume_name(&format!("{letter}:")).unwrap();
        assert_eq!(disk::label(&real).unwrap().0, "REWINDTEST");
        let step = |text: &str| println!("{text}");

        let facts = drive_facts(letter, &[], None).unwrap();
        println!(
            "{facts:?}, identity found again: {:?}",
            disk::find(&facts.volume)
        );
        assert!(!facts.system);
        assert_eq!(disk::find(&facts.volume).as_ref(), Some(&real));
        let first = PlaceDisk {
            id: 0,
            parent: None,
            layer: None,
        };
        let place = Place {
            id: 99,
            target: Target::Drive(letter),
            volume: facts.volume,
            stage: Stage::Copying,
            mode: DriveMode::Frozen,
            next_mode: DriveMode::Frozen,
            disks: vec![first],
            floor: 0,
            size_bytes: 0,
            old_bytes: 0,
            failed: None,
            link: None,
        };
        let file = |name: &str| PathBuf::from(format!(r"{letter}:\{name}"));
        let read = |name: &str| fs::read_to_string(file(name)).ok();
        // What a restart does to the disk of Rewind.
        let restart = |shown: &Path| {
            vhd::close_file(shown);
            assert!(!facts_of(&place).attached);
        };
        let paths = Files::of(&place).unwrap().paths;

        fs::create_dir_all(file("folder")).unwrap();
        fs::write(file(r"folder\a.txt"), "a").unwrap();
        fs::write(file("gone.txt"), "gone").unwrap();
        fs::hard_link(file(r"folder\a.txt"), file("same.txt")).unwrap();
        step("copy in");
        println!("{} bytes", copy_in(&place).unwrap());
        assert_eq!(read("gone.txt").as_deref(), Some("gone"));

        step("catch up");
        fs::remove_file(file("gone.txt")).unwrap();
        fs::write(file("late.txt"), "late").unwrap();
        catch_up(&place).unwrap();
        assert!(disk::volume_name(&format!("{letter}:")).is_err());

        step("throwaway, twice");
        attach_throwaway(&place, 0).unwrap();
        assert!(facts_of(&place).attached);
        assert_eq!(read("same.txt").as_deref(), Some("a"));
        assert_eq!(read("late.txt").as_deref(), Some("late"));
        assert_eq!(read("gone.txt"), None);
        fs::write(file("junk.txt"), "junk").unwrap();
        attach_throwaway(&place, 0).unwrap();
        assert!(
            read("junk.txt").is_some(),
            "a second call must change nothing"
        );
        restart(&paths.throwaway());
        attach_throwaway(&place, 0).unwrap();
        assert_eq!(read("junk.txt"), None);
        restart(&paths.throwaway());

        step("changes that stay");
        create_disk(&place, 1, 0).unwrap();
        attach(&place, 1).unwrap();
        fs::write(file("kept.txt"), "kept").unwrap();
        files::flush_volume(&file("kept.txt")).unwrap();
        restart(&paths.disk(1));
        attach_throwaway(&place, 1).unwrap();
        assert_eq!(read("kept.txt").as_deref(), Some("kept"));

        step("delete the originals");
        assert_eq!(delete_originals(&place).unwrap(), 0);
        assert!(!Path::new(&real).join("late.txt").exists());
        assert_eq!(read("late.txt").as_deref(), Some("late"));
        restart(&paths.throwaway());

        step("copy out");
        println!("space: {:?}", check_copy_out(&place, 1));
        copy_out(&place, 1).unwrap();
        put_back(&place).unwrap();
        assert_eq!(disk::volume_name(&format!("{letter}:")).unwrap(), real);
        for (name, text) in [
            ("same.txt", "a"),
            ("late.txt", "late"),
            ("kept.txt", "kept"),
        ] {
            assert_eq!(read(name).as_deref(), Some(text));
        }
        delete_files(&place).unwrap();
        assert!(!file("Rewind").exists());
    }

    fn facts_of(place: &Place) -> PlaceFacts {
        facts(place).unwrap()
    }
}
