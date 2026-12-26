//! "Drives and folders": what the page says and offers. Nothing here draws or runs anything.

use crate::model::Confirmation;
use rewind_core::status::{Drive, DriveMode, Folder, Protection, Status};

/// The drive that Windows starts from. It always follows the state of the PC.
const WINDOWS_DRIVE: char = 'C';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceId {
    Drive(char),
    Folder(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceJob {
    Set(PlaceId, DriveMode),
    /// Delete the originals that are left after the files were moved into Rewind.
    Clean(PlaceId),
    /// Take a folder off the list.
    Forget(u32),
    /// Delete a copy of a folder on C: that no folder uses any more.
    DeleteCopy(u32),
    /// Its path is kept by the window.
    Add(DriveMode),
}

/// The buttons beside a drive or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    Change,
    /// Stop taking a folder off the list.
    Keep,
    Remove,
}

/// One line of the list, a drive or a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub id: PlaceId,
    /// "D:" or the path of the folder.
    pub name: String,
    pub facts: String,
    pub mode: DriveMode,
    pub next_mode: DriveMode,
    pub prepared: bool,
    /// Why it cannot be changed.
    pub refusal: Option<String>,
    pub old_files_gb: Option<u64>,
    /// What is going on or what to do next, in the words of `rewind.exe`.
    pub note: Option<String>,
    /// The drive of a folder that has the same setting, so that the folder has no effect.
    pub same_as: Option<char>,
}

impl Place {
    /// "drive D:" or "the folder D:\School", for use inside a sentence.
    fn called(&self) -> String {
        match self.id {
            PlaceId::Drive(_) => format!("drive {}", self.name),
            PlaceId::Folder(_) => format!("the folder {}", self.name),
        }
    }

    /// The setting that "Change" leads to.
    pub fn other_mode(&self) -> DriveMode {
        opposite(self.next_mode)
    }

    fn is_folder_on_c(&self) -> bool {
        matches!(self.id, PlaceId::Folder(_)) && drive_letter(&self.name) == Some(WINDOWS_DRIVE)
    }

    pub fn offers(&self) -> &'static [Offer] {
        use Offer::*;
        let thawed = (self.mode, self.next_mode) == (DriveMode::AlwaysThawed, self.mode);
        match (self.id, &self.refusal) {
            (PlaceId::Folder(_), Some(_)) if self.is_folder_on_c() && thawed => &[Keep],
            (_, Some(_)) => &[],
            (PlaceId::Drive(_), None) => &[Change],
            // C: is wiped anyway, so a folder there cannot be set to FROZEN.
            _ if self.is_folder_on_c() && self.other_mode() == DriveMode::Frozen => &[Remove],
            _ => &[Change, Remove],
        }
    }

    /// What is different after the next restart.
    pub fn pending(&self) -> Option<&'static str> {
        match (self.mode, self.next_mode) {
            (DriveMode::AlwaysThawed, DriveMode::Frozen) => Some("After the next restart: FROZEN"),
            (DriveMode::Frozen, DriveMode::AlwaysThawed) => {
                Some("After the next restart: Always THAWED")
            }
            _ => None,
        }
    }

    /// The first time, all files are moved, and that works only while the PC is THAWED.
    pub fn needs_thawed_pc(&self, protection: Protection) -> bool {
        !self.prepared && self.other_mode() != self.mode && protection != Protection::Thawed
    }
}

pub fn opposite(mode: DriveMode) -> DriveMode {
    match mode {
        DriveMode::Frozen => DriveMode::AlwaysThawed,
        DriveMode::AlwaysThawed => DriveMode::Frozen,
    }
}

pub fn word(mode: DriveMode) -> &'static str {
    match mode {
        DriveMode::Frozen => "FROZEN",
        DriveMode::AlwaysThawed => "Always THAWED",
    }
}

pub fn drive_facts(drive: &Drive) -> String {
    let label = drive.label.trim();
    let comma = if label.is_empty() { "" } else { ", " };
    let mut facts = format!(
        "{label}{comma}{} GB, {} GB free",
        drive.size_gb, drive.free_gb
    );
    if let Some(reason) = &drive.cannot_freeze {
        facts += &format!(". Cannot be frozen: {reason}");
    }
    facts
}

pub fn drives(status: &Status) -> Vec<Place> {
    let place = |drive: &Drive| Place {
        id: PlaceId::Drive(drive.letter),
        name: format!("{}:", drive.letter),
        facts: drive_facts(drive),
        mode: drive.mode,
        next_mode: drive.next_mode,
        prepared: drive.prepared,
        refusal: drive.cannot_freeze.clone(),
        old_files_gb: drive.old_files_gb,
        note: drive.note.clone(),
        same_as: None,
    };
    status.drives.iter().map(place).collect()
}

pub fn folders(status: &Status) -> Vec<Place> {
    let place = |folder: &Folder| {
        let letter = drive_letter(&folder.path);
        Place {
            id: PlaceId::Folder(folder.id),
            name: folder.path.clone(),
            facts: folder
                .size_gb
                .map_or_else(String::new, |size| format!("{size} GB")),
            mode: folder.mode,
            next_mode: folder.next_mode,
            prepared: folder.prepared,
            refusal: folder.cannot_change.clone(),
            old_files_gb: folder.old_files_gb,
            note: folder.note.clone(),
            same_as: letter.filter(|_| folder.follows_drive),
        }
    };
    status.folders.iter().map(place).collect()
}

pub fn find(status: &Status, id: PlaceId) -> Option<Place> {
    let mut all = drives(status).into_iter().chain(folders(status));
    all.find(|place| place.id == id)
}

/// The setting of a whole drive from the next restart on. `None` for a drive Rewind does not list.
fn drive_mode(drives: &[Drive], letter: char) -> Option<DriveMode> {
    if letter == WINDOWS_DRIVE {
        return Some(DriveMode::Frozen);
    }
    let drive = drives.iter().find(|drive| drive.letter == letter)?;
    Some(drive.next_mode)
}

fn drive_letter(path: &str) -> Option<char> {
    let mut chars = path.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    (letter.is_ascii_uppercase() && chars.next() == Some(':')).then_some(letter)
}

pub fn same_path(one: &str, other: &str) -> bool {
    let plain = |path: &str| path.trim_end_matches('\\').to_lowercase();
    plain(one) == plain(other)
}

/// The only setting that makes sense for a folder: the one its drive does not have. Or the reason
/// why there is none. `rewind.exe` checks everything else.
pub fn setting_for(path: &str, drives: &[Drive]) -> Result<DriveMode, String> {
    let Some(letter) = drive_letter(path) else {
        return Err("Choose a folder on a drive of this PC.".into());
    };
    if path.trim_end_matches('\\').len() <= 2 {
        return Err("This is a whole drive. Use the list of drives above.".into());
    }
    if letter == WINDOWS_DRIVE {
        return Ok(DriveMode::AlwaysThawed);
    }
    match drives.iter().find(|drive| drive.letter == letter) {
        None => Err(format!(
            "Rewind never wipes drive {letter}:, so there is nothing to choose."
        )),
        Some(drive) if keeps_files(drive) => Ok(DriveMode::Frozen),
        Some(_) => Err(format!(
            "Drive {letter}: is FROZEN or changing. A folder on it can have its own setting only \
             while {letter}: is Always THAWED."
        )),
    }
}

fn keeps_files(drive: &Drive) -> bool {
    drive.mode == DriveMode::AlwaysThawed && drive.next_mode == DriveMode::AlwaysThawed
}

/// Files that are moved back to a FROZEN drive would be wiped.
pub fn cannot_remove(folder: &Place, drives: &[Drive]) -> Option<String> {
    let letter = drive_letter(&folder.name)?;
    let mut drives = drives.iter();
    let is_kept = drives.any(|drive| drive.letter == letter && keeps_files(drive));
    let must_wait = folder.prepared && letter != WINDOWS_DRIVE && !is_kept;
    must_wait.then(|| {
        format!("Drive {letter}: is FROZEN. Set it to Always THAWED and restart the PC first.")
    })
}

/// Whether "Undo last update" takes more than Windows back.
pub fn has_frozen(status: &Status) -> bool {
    let drives = status.drives.iter().map(|drive| drive.mode);
    let folders = folders(status);
    let folders = folders.iter().filter(|folder| !folder.is_folder_on_c());
    drives
        .chain(folders.map(|folder| folder.mode))
        .any(|mode| mode == DriveMode::Frozen)
}

/// The text beside "Drives and folders" on the main screen.
pub fn summary(status: &Status) -> String {
    let thawed: Vec<String> = status
        .drives
        .iter()
        .filter(|drive| drive.mode == DriveMode::AlwaysThawed)
        .map(|drive| format!("{}:", drive.letter))
        .collect();
    let mut text = match thawed.as_slice() {
        _ if status.protection != Protection::Frozen => String::new(),
        [] => String::new(),
        [one] => format!("Drive {one} is always THAWED. Its files are not wiped."),
        [first @ .., last] => format!(
            "Drives {} and {last} are always THAWED. Their files are not wiped.",
            first.join(", ")
        ),
    };
    if text.is_empty() {
        text = "Choose what is wiped at a restart and what stays.".into();
    }
    let has_old_files = drives(status)
        .iter()
        .chain(&folders(status))
        .any(|place| place.old_files_gb.is_some());
    if has_old_files {
        text += " You can delete old files there.";
    }
    text
}

impl PlaceJob {
    /// `path` is only used to add a folder.
    pub fn args(self, path: &str) -> Vec<String> {
        let mode = |mode| match mode {
            DriveMode::Frozen => "frozen".to_owned(),
            DriveMode::AlwaysThawed => "thawed".to_owned(),
        };
        let place = |job: &str, id| match id {
            PlaceId::Drive(letter) => ["drives".into(), job.into(), letter.to_string()],
            PlaceId::Folder(id) => ["folders".into(), job.into(), id.to_string()],
        };
        match self {
            PlaceJob::Set(id, to) => [place("set", id).to_vec(), vec![mode(to)]].concat(),
            PlaceJob::Clean(id) => place("clean", id).to_vec(),
            PlaceJob::Forget(id) => place("remove", PlaceId::Folder(id)).to_vec(),
            PlaceJob::DeleteCopy(id) => place("delete-copy", PlaceId::Folder(id)).to_vec(),
            PlaceJob::Add(to) => vec!["folders".into(), "add".into(), path.into(), mode(to)],
        }
    }

    pub fn running_title(self) -> &'static str {
        match self {
            PlaceJob::Set(PlaceId::Drive(_), _) => "Changing the drive",
            PlaceJob::Set(PlaceId::Folder(_), _) => "Changing the folder",
            PlaceJob::Clean(_) => "Deleting the old files",
            PlaceJob::DeleteCopy(_) => "Deleting the old copy",
            PlaceJob::Forget(_) => "Removing the folder from the list",
            PlaceJob::Add(_) => "Adding the folder",
        }
    }

    /// `None` if the place is gone.
    pub fn confirmation(self, status: &Status, path: &str) -> Option<Confirmation> {
        const MOVE: &str = "Rewind first copies all its files into its own storage and checks them. This can take hours. You can keep working, but leave the PC on. This page says when to restart. The original files stay until you delete them here.";
        const COPY: &str = "Rewind first copies its files and checks them. This can take hours. You can keep working, but leave the PC on. This page says when to restart. After that restart, choose Freeze PC.";
        const FROZEN: &str = "After the next restart, it goes back to how it was at every restart. Game updates on it are lost too.";
        const THAWED: &str = "After the next restart, it is never wiped. Changes made before that \
                              restart can still be wiped.";
        let (title, lost, then, confirm) = match self {
            PlaceJob::Set(id, mode) => {
                let place = find(status, id)?;
                let name = place.called();
                let (title, then) = match mode {
                    _ if mode == place.mode => {
                        (format!("Keep the setting of {name}?"), String::new())
                    }
                    DriveMode::Frozen => (format!("Freeze {name}?"), FROZEN.into()),
                    DriveMode::AlwaysThawed => (format!("Always thaw {name}?"), THAWED.to_owned()),
                };
                let then = match mode {
                    _ if mode == place.mode => format!("It stays {}, as it is now.", word(mode)),
                    _ if place.prepared => then,
                    _ if place.is_folder_on_c() => COPY.into(),
                    _ => format!("{MOVE}\n\n{then}"),
                };
                let confirm = match mode {
                    _ if mode == place.mode => "Keep setting",
                    DriveMode::Frozen => "Freeze",
                    DriveMode::AlwaysThawed => "Always thaw",
                };
                (title, None, then, confirm)
            }
            PlaceJob::Clean(id) => {
                let place = find(status, id)?;
                let (name, size) = (place.called(), place.old_files_gb?);
                (
                    format!("Delete the old files of {name}?"),
                    Some(format!(
                        "The original files from before the move ({size} GB). You cannot undo this."
                    )),
                    "The files that you use now stay. Open some of them first and check that they \
                     work."
                        .into(),
                    "Delete old files",
                )
            }
            PlaceJob::DeleteCopy(id) => {
                let copy = status.old_copies.iter().find(|copy| copy.id == id)?;
                (
                    "Delete this old copy?".into(),
                    Some(format!(
                        "The old copy of {}{}, with all files in it. You cannot undo this.",
                        copy.path,
                        copy.size_gb
                            .map_or_else(String::new, |size| format!(" ({size} GB)"))
                    )),
                    "The folder that you use now stays as it is.".into(),
                    "Delete copy",
                )
            }
            PlaceJob::Forget(id) => {
                let place = find(status, PlaceId::Folder(id))?;
                let drive = drive_letter(&place.name)?;
                let mode = match drive_mode(&status.drives, drive) {
                    Some(DriveMode::Frozen) if drive == WINDOWS_DRIVE => {
                        "Drive C: is wiped at every restart while the PC is FROZEN, so changes in \
                         this folder will be wiped too."
                    }
                    Some(DriveMode::Frozen) => "That drive is FROZEN.",
                    _ => "That drive is always THAWED, so the folder is not wiped any more.",
                };
                let restart = if place.prepared {
                    " Rewind moves them back first, which can take a while. Restart the PC to \
                     finish."
                } else {
                    ""
                };
                (
                    "Remove this folder from the list?".into(),
                    None,
                    format!(
                        "{}\n\nThe files are not deleted.{restart} The folder then follows drive {drive}:. \
                         {mode}",
                        place.name
                    ),
                    "Remove from list",
                )
            }
            PlaceJob::Add(DriveMode::Frozen) => (
                "Freeze this folder?".into(),
                None,
                format!("{path}\n\nGoes back to how it is now at every restart.\n\n{MOVE}"),
                "Freeze",
            ),
            PlaceJob::Add(DriveMode::AlwaysThawed) => (
                "Always thaw this folder?".into(),
                None,
                format!(
                    "{path}\n\nNever wiped. Right for games, so that their updates stay.\n\n{COPY}"
                ),
                "Always thaw",
            ),
        };
        Some(Confirmation {
            title: title.into(),
            lost: lost.map(Into::into),
            then: then.into(),
            confirm,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DriveMode::*;

    fn drive(letter: char, mode: DriveMode) -> Drive {
        Drive {
            letter,
            label: "Games".into(),
            size_gb: 465,
            free_gb: 120,
            mode,
            next_mode: mode,
            prepared: false,
            cannot_freeze: None,
            note: None,
            old_files_gb: None,
        }
    }

    #[test]
    fn a_folder_gets_the_setting_its_drive_does_not_have() {
        let drives = [drive('D', AlwaysThawed), drive('E', Frozen)];
        assert_eq!(setting_for(r"C:\Games", &drives), Ok(AlwaysThawed));
        assert_eq!(setting_for(r"d:\School", &drives), Ok(Frozen));
        let refused = |path| setting_for(path, &drives).unwrap_err();
        assert!(refused(r"E:\Games").contains("is FROZEN or changing"));
        assert!(refused(r"D:\").contains("whole drive"));
        assert!(refused("D:").contains("whole drive"));
        assert!(refused(r"X:\Stick").contains("never wipes drive X:"));
        assert!(refused(r"\\server\share").contains("drive of this PC"));
    }

    #[test]
    fn commands_match_the_contract() {
        let args = |job: PlaceJob| job.args(r"D:\My School").join("|");
        let drive = PlaceId::Drive('D');
        let folder = PlaceId::Folder(3);
        assert_eq!(args(PlaceJob::Set(drive, Frozen)), "drives|set|D|frozen");
        assert_eq!(
            args(PlaceJob::Set(folder, AlwaysThawed)),
            "folders|set|3|thawed"
        );
        assert_eq!(args(PlaceJob::Clean(drive)), "drives|clean|D");
        assert_eq!(args(PlaceJob::Clean(folder)), "folders|clean|3");
        assert_eq!(args(PlaceJob::Forget(3)), "folders|remove|3");
        assert_eq!(args(PlaceJob::DeleteCopy(4)), "folders|delete-copy|4");
        assert_eq!(
            args(PlaceJob::Add(Frozen)),
            r"folders|add|D:\My School|frozen"
        );
    }

    #[test]
    fn paths_are_the_same_in_any_case() {
        assert!(same_path(r"C:\Games\", r"c:\games"));
        assert!(!same_path(r"C:\Games", r"C:\Games2"));
    }

    #[test]
    fn a_moved_folder_cannot_leave_the_list_while_its_drive_is_wiped() {
        let mut folder = Place {
            id: PlaceId::Folder(1),
            name: r"D:\School".into(),
            facts: String::new(),
            mode: Frozen,
            next_mode: Frozen,
            prepared: true,
            refusal: None,
            old_files_gb: None,
            note: None,
            same_as: None,
        };
        assert_eq!(cannot_remove(&folder, &[drive('D', AlwaysThawed)]), None);
        assert!(cannot_remove(&folder, &[drive('D', Frozen)]).is_some());
        let mut changing = drive('D', AlwaysThawed);
        changing.next_mode = Frozen;
        assert!(cannot_remove(&folder, &[changing]).is_some());
        folder.prepared = false;
        assert_eq!(cannot_remove(&folder, &[drive('D', Frozen)]), None);
    }

    #[test]
    fn a_folder_on_c_is_only_offered_what_rewind_accepts() {
        let folder = |path: &str, mode, next_mode, leaving: bool| Place {
            id: PlaceId::Folder(1),
            name: path.into(),
            facts: String::new(),
            mode,
            next_mode,
            prepared: true,
            refusal: leaving.then(|| "It is being taken off the list.".into()),
            old_files_gb: None,
            note: None,
            same_as: None,
        };
        let offers = |path, mode, next, leaving| folder(path, mode, next, leaving).offers();
        let (c, d) = (r"C:\Games", r"D:\School");
        assert_eq!(
            offers(c, AlwaysThawed, AlwaysThawed, false),
            [Offer::Remove]
        );
        // Being added. "Change" tries again if the copy failed.
        let both = [Offer::Change, Offer::Remove];
        assert_eq!(offers(c, Frozen, Frozen, false), both);
        assert_eq!(offers(c, Frozen, AlwaysThawed, false), [Offer::Remove]);
        // Being removed.
        assert_eq!(offers(c, AlwaysThawed, AlwaysThawed, true), [Offer::Keep]);
        assert_eq!(offers(c, AlwaysThawed, Frozen, true), []);
        assert_eq!(offers(d, Frozen, Frozen, false), both);
        assert_eq!(offers(d, Frozen, Frozen, true), []);
    }
}
