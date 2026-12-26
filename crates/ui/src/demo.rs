//! Made-up PCs for development and screenshots: `rewind-ui --demo <state>`.
//! The owner password of all of them is 123456.

use crate::{
    model::{Action, Failure},
    places::{PlaceId, PlaceJob},
    runner::Backend,
    secret::Secret,
    view::{Page, PasswordPage, Start},
};
use rewind_core::{
    status::{Drive, DriveMode, Folder, OldCopy, Outcome, Protection, Status},
    types::{BootTarget, Booted, Session},
};
use std::{sync::Mutex, thread, time::Duration};

const PASSWORD: &str = "123456";
const GAMES: &str = r"C:\Program Files (x86)\Steam\steamapps\common";

pub const STATES: &[&str] = &[
    "not-installed",
    "setup-password",
    "frozen",
    "frozen-first",
    "frozen-warning",
    "problem-full",
    "setup-too-big",
    "problem-warning",
    "thawed",
    "thawed-note",
    "finishing",
    "original",
    "original-thawed",
    "unprotected",
    "unprotected-signin",
    "unprotected-home",
    "unprotected-unknown",
    "unprotected-restart",
    "problem",
    "problem-thawed",
    "getting-ready",
    "checking",
    "missing",
    "signin-frozen",
    "signin-thawed",
    "signin-wrong",
    "signin-wait",
    "signin-caps",
    "signin-original",
    "signed-out",
    "forgot",
    "forgot-confirm",
    "forgot-refused",
    "forgot-error",
    "no-password",
    "no-password-original",
    "change-password",
    "new-password",
    "running",
    "running-thaw",
    "error",
    "success",
    "restart-first",
    "confirm-rollback-places",
    "restarting",
    "restarting-freeze",
    "more",
    "more-original",
    "confirm-setup",
    "confirm-thaw",
    "confirm-freeze",
    "confirm-discard",
    "confirm-rollback",
    "confirm-restart",
    "confirm-original",
    "confirm-repair",
    "confirm-remove",
    "setup-no-drives",
    "setup-three-drives",
    "setup-folders",
    "setup-folders-confirm",
    "places",
    "places-thawed",
    "places-no-drives",
    "places-three-drives",
    "places-pending",
    "places-old-files",
    "places-folders",
    "places-moving",
    "places-folder-refused",
    "places-drive-refused",
    "places-done",
    "places-old-copies",
    "confirm-old-copy",
    "thaw-first",
    "administrator",
    "administrator-refused",
    "confirm-freeze-drive",
    "confirm-freeze-again",
    "confirm-thaw-drive",
    "confirm-old-files",
    "confirm-add-folder",
    "confirm-add-games",
    "confirm-remove-folder",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Normal,
    StatusHangs,
    StatusFails,
    ActionHangs,
    ActionFails,
    NoRestart,
    TooManyTries,
    FolderFails,
    DriveFails,
    RestartFirst,
    SetupFails,
    /// The question of Windows for an administrator.
    Refused,
}

pub struct Demo {
    status: Mutex<Status>,
    behaviour: Behaviour,
    signed_in: bool,
    caps_lock: bool,
    uptime: Duration,
    note: bool,
    is_administrator: bool,
    folder: &'static str,
}

pub fn scene(name: &str) -> Option<(Demo, Start)> {
    use Behaviour::*;
    use Protection::*;
    const D: PlaceId = PlaceId::Drive('D');
    let ask = |job| Start::Confirm(Action::Place(job));
    let (protection, behaviour, start) = match name {
        "not-installed" => (NotInstalled, Normal, Start::Home),
        "setup-password" => (NotInstalled, Normal, Start::Password(PasswordPage::Create)),
        "frozen" | "frozen-first" | "frozen-warning" | "signin-frozen" | "signin-caps"
        | "no-password" => (Frozen, Normal, Start::Home),
        "thawed" | "thawed-note" | "signin-thawed" => (Thawed, Normal, Start::Home),
        "finishing" => (Finishing, Normal, Start::Home),
        "original" | "original-thawed" | "signin-original" | "no-password-original" => {
            (Original, Normal, Start::Home)
        }
        "unprotected" | "unprotected-signin" | "unprotected-home" | "unprotected-unknown" => {
            (Problem, Normal, Start::Home)
        }
        "unprotected-restart" => (Problem, Normal, Start::Confirm(Action::Restart)),
        "problem" | "problem-warning" | "problem-full" | "problem-thawed" | "getting-ready" => {
            (Problem, Normal, Start::Home)
        }
        "checking" => (Frozen, StatusHangs, Start::Home),
        "missing" => (Frozen, StatusFails, Start::Home),
        "signin-wrong" => (Frozen, Normal, Start::SignIn("654321")),
        "signin-wait" => (Frozen, TooManyTries, Start::SignIn("654321")),
        "signed-out" => (Thawed, Normal, Start::SignedOut),
        "forgot" => (Frozen, Normal, Start::Forgot),
        "forgot-confirm" => (Frozen, Normal, Start::Confirm(Action::Rescue)),
        "forgot-refused" => (Frozen, Refused, Start::Run(Action::Rescue)),
        "forgot-error" => (Frozen, ActionFails, Start::Run(Action::Rescue)),
        "change-password" => (Frozen, Normal, Start::Password(PasswordPage::Change)),
        "new-password" => (Original, Normal, Start::Password(PasswordPage::Reset)),
        "setup-too-big" => (NotInstalled, SetupFails, Start::Run(Action::Setup)),
        "running" => (NotInstalled, ActionHangs, Start::Run(Action::Setup)),
        "running-thaw" => (Frozen, ActionHangs, Start::Run(Action::Thaw)),
        "error" => (Thawed, ActionFails, Start::Run(Action::Freeze)),
        "restart-first" => (Thawed, RestartFirst, Start::Run(Action::Freeze)),
        "confirm-rollback-places" => (Frozen, Normal, Start::Confirm(Action::RollBack)),
        "success" => (Original, NoRestart, Start::Run(Action::Repair)),
        "restarting" => (Frozen, Normal, Start::Run(Action::Thaw)),
        "restarting-freeze" => (Thawed, Normal, Start::Run(Action::Freeze)),
        "more" => (Frozen, Normal, Start::More),
        "more-original" => (Original, Normal, Start::More),
        "confirm-setup" => (NotInstalled, Normal, Start::Confirm(Action::Setup)),
        "confirm-thaw" => (Frozen, Normal, Start::Confirm(Action::Thaw)),
        "confirm-freeze" => (Thawed, Normal, Start::Confirm(Action::Freeze)),
        "confirm-discard" => (Thawed, Normal, Start::Confirm(Action::Discard)),
        "confirm-rollback" => (Frozen, Normal, Start::Confirm(Action::RollBack)),
        "confirm-restart" => (Problem, Normal, Start::Confirm(Action::Restart)),
        "confirm-original" => (Frozen, Normal, Start::Confirm(Action::Original)),
        "confirm-repair" => (Original, Normal, Start::Confirm(Action::Repair)),
        "confirm-remove" => (Original, Normal, Start::Confirm(Action::Remove)),
        "setup-no-drives" | "setup-three-drives" => (NotInstalled, Normal, Start::Home),
        "setup-folders" => (NotInstalled, Normal, Start::SetupFolders(Page::Home)),
        "setup-folders-confirm" => (
            NotInstalled,
            Normal,
            Start::SetupFolders(Page::Confirm(Action::Setup)),
        ),
        "places"
        | "places-no-drives"
        | "places-three-drives"
        | "places-pending"
        | "places-old-files"
        | "places-folders" => (Frozen, Normal, Start::Places),
        "places-old-copies" => (Frozen, Normal, Start::Places),
        "confirm-old-copy" => (Frozen, Normal, ask(PlaceJob::DeleteCopy(4))),
        "places-thawed" | "places-moving" => (Thawed, Normal, Start::Places),
        "places-folder-refused" => (Thawed, FolderFails, Start::RunAdd(r"C:\Windows")),
        "places-drive-refused" => (
            Thawed,
            DriveFails,
            Start::Run(Action::Place(PlaceJob::Set(D, DriveMode::Frozen))),
        ),
        "places-done" => (
            Thawed,
            Normal,
            Start::Run(Action::Place(PlaceJob::Set(D, DriveMode::Frozen))),
        ),
        "thaw-first" => (Frozen, Normal, Start::ThawFirst),
        "administrator" => (Thawed, Normal, Start::Administrator),
        "administrator-refused" => (Thawed, Refused, Start::Administrator),
        "confirm-freeze-drive" => (Thawed, Normal, ask(PlaceJob::Set(D, DriveMode::Frozen))),
        "confirm-freeze-again" => (Frozen, Normal, ask(PlaceJob::Set(D, DriveMode::Frozen))),
        "confirm-thaw-drive" => (
            Frozen,
            Normal,
            ask(PlaceJob::Set(D, DriveMode::AlwaysThawed)),
        ),
        "confirm-old-files" => (Frozen, Normal, ask(PlaceJob::Clean(D))),
        "confirm-add-folder" => (
            Thawed,
            Normal,
            Start::AddFolder(r"D:\School computers", DriveMode::Frozen),
        ),
        "confirm-add-games" => (
            Thawed,
            Normal,
            Start::AddFolder(GAMES, DriveMode::AlwaysThawed),
        ),
        "confirm-remove-folder" => (Thawed, Normal, ask(PlaceJob::Forget(1))),
        _ => return None,
    };
    let mut status = status(protection);
    let installed = protection != NotInstalled;
    if name.starts_with("unprotected") {
        status.booted = Booted::Original;
        let reason = "Rewind did not start, so this PC runs the original Windows and is not \
                      protected. Do not let customers use it. Restart the PC. If this comes back, \
                      repair Rewind.";
        status.problem = (name != "unprotected-unknown").then(|| reason.into());
    }
    match name {
        "frozen-warning" | "problem-warning" => {
            status.warning = Some(
                "The disk is getting full. 45 GB of free space is needed on the real disk, and \
                 there are 38 GB. Delete or move files from it, such as games in a folder that is \
                 never wiped."
                    .into(),
            );
        }
        "problem-full" => {
            status.problem = Some(
                "The disk is too full. After a restart Windows may not start. Make room before \
                 you restart this PC. 45 GB of free space is needed on the real disk, and there \
                 are 9 GB. Delete or move files from it, such as games in a folder that is never \
                 wiped."
                    .into(),
            );
        }
        "setup-too-big" => status.free_gb = 117,
        "frozen-first" => (status.can_roll_back, status.layer_count) = (false, 1),
        "original-thawed" => next_is_thawed(&mut status),
        "problem-thawed" => {
            next_is_thawed(&mut status);
            status.problem =
                Some("Changes are not kept yet. Restart the PC to finish thawing.".into());
        }
        "no-password" | "no-password-original" => status.password_set = false,
        "setup-no-drives" | "places-no-drives" => status.drives.clear(),
        "setup-three-drives" | "places-three-drives" => {
            status.drives.push(Drive {
                mode: if installed {
                    DriveMode::Frozen
                } else {
                    DriveMode::AlwaysThawed
                },
                next_mode: if installed {
                    DriveMode::Frozen
                } else {
                    DriveMode::AlwaysThawed
                },
                prepared: installed,
                ..drive('E', "School", 931, 402)
            });
            status.drives.push(Drive {
                cannot_freeze: Some("It is not an NTFS drive.".into()),
                ..drive('F', "Backup", 1863, 977)
            });
        }
        "places-pending" => {
            status.drives[0].prepared = true;
            status.drives[0].next_mode = DriveMode::Frozen;
            status.drives[0].note = Some("Restart the PC to finish.".into());
        }
        "places-old-files" | "confirm-old-files" | "confirm-thaw-drive" => {
            status.drives[0] = Drive {
                mode: DriveMode::Frozen,
                next_mode: DriveMode::Frozen,
                prepared: true,
                old_files_gb: (name != "confirm-thaw-drive").then_some(214),
                ..drive('D', "School", 931, 402)
            };
        }
        "places-old-copies" | "confirm-old-copy" => {
            let copy = |id, path: &str, size_gb, needed| OldCopy {
                id,
                path: path.into(),
                size_gb: Some(size_gb),
                needed,
            };
            status.old_copies = vec![
                copy(4, r"C:\Riot Games", 41, false),
                copy(5, r"C:\Games\Offline", 96, true),
            ];
        }
        "confirm-freeze-again" => status.drives[0].prepared = true,
        "places-folders"
        | "confirm-rollback-places"
        | "confirm-remove-folder"
        | "places-folder-refused" => {
            status.folders = vec![
                Folder {
                    id: 1,
                    path: r"D:\School computers".into(),
                    size_gb: Some(38),
                    mode: DriveMode::Frozen,
                    next_mode: DriveMode::Frozen,
                    prepared: true,
                    follows_drive: false,
                    cannot_change: None,
                    note: None,
                    old_files_gb: None,
                },
                Folder {
                    id: 2,
                    path: GAMES.into(),
                    size_gb: None,
                    mode: DriveMode::AlwaysThawed,
                    next_mode: DriveMode::AlwaysThawed,
                    prepared: true,
                    follows_drive: false,
                    cannot_change: None,
                    note: None,
                    old_files_gb: None,
                },
            ];
        }
        "places-moving" => {
            let folder = |id, path: &str, mode, leaving: bool, note: &str| Folder {
                id,
                path: path.into(),
                size_gb: Some(41),
                mode,
                next_mode: mode,
                prepared: leaving,
                follows_drive: false,
                cannot_change: leaving.then(|| "It is being taken off the list.".into()),
                note: Some(note.into()),
                old_files_gb: None,
            };
            let adding = "Its files are being copied. It is not Always THAWED yet. You can keep \
                          working.";
            let leaving = "Its files are being copied back.";
            status.folders = vec![
                folder(1, r"C:\Riot Games", DriveMode::Frozen, false, adding),
                folder(2, r"C:\Games", DriveMode::AlwaysThawed, true, leaving),
            ];
        }
        _ => {}
    }
    let signed_out = name.starts_with("signin")
        || name.starts_with("no-password")
        || name.starts_with("forgot")
        || (name.starts_with("unprotected") && name != "unprotected-home")
        || matches!(name, "signed-out" | "new-password");
    let seconds = if name == "getting-ready" { 20 } else { 3600 };
    Some((
        Demo {
            status: Mutex::new(status),
            behaviour,
            signed_in: protection != NotInstalled && !signed_out,
            caps_lock: name == "signin-caps",
            uptime: Duration::from_secs(seconds),
            note: name == "thawed-note",
            is_administrator: !matches!(
                name,
                "administrator"
                    | "administrator-refused"
                    | "signin-wait"
                    | "unprotected"
                    | "unprotected-unknown"
                    | "unprotected-restart"
            ),
            folder: GAMES,
        },
        start,
    ))
}

fn next_is_thawed(status: &mut Status) {
    status.can_roll_back = false;
    status.next_boot = Some(BootTarget::Layer(3));
    status.layer_count = 4;
}

fn status(protection: Protection) -> Status {
    let installed = protection != Protection::NotInstalled;
    let (booted, next_boot) = match protection {
        Protection::NotInstalled => (Booted::Original, None),
        Protection::Original => (Booted::Original, Some(BootTarget::Session(Session::A))),
        Protection::Thawed => (Booted::Layer(3), Some(BootTarget::Layer(3))),
        _ => (
            Booted::Session(Session::A),
            Some(BootTarget::Session(Session::B)),
        ),
    };
    let saved = matches!(
        protection,
        Protection::Frozen | Protection::Original | Protection::Problem
    );
    Status {
        protection,
        problem: (protection == Protection::Problem).then(|| {
            "The PC restarted by itself 3 times without reaching the right disk, so Rewind \
             stopped."
                .into()
        }),
        warning: None,
        layer: installed.then_some(2),
        layer_count: match protection {
            Protection::NotInstalled => 0,
            Protection::Thawed => 4,
            _ => 3,
        },
        can_roll_back: saved,
        booted,
        next_boot,
        windows: "Windows 11 Pro 24H2 (build 26100)".into(),
        secure_boot: Some(true),
        free_gb: 212,
        password_set: installed,
        drives: vec![drive('D', "Games", 465, 120)],
        folders: vec![],
        old_copies: vec![],
    }
}

fn drive(letter: char, label: &str, size_gb: u64, free_gb: u64) -> Drive {
    Drive {
        letter,
        label: label.into(),
        size_gb,
        free_gb,
        mode: DriveMode::AlwaysThawed,
        next_mode: DriveMode::AlwaysThawed,
        prepared: false,
        cannot_freeze: None,
        note: None,
        old_files_gb: None,
    }
}

fn failure(message: &str) -> Failure {
    Failure {
        message: message.into(),
        detail: None,
    }
}

fn hang() -> ! {
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

impl Demo {
    pub fn access(&self) -> Option<Secret> {
        self.signed_in.then(|| PASSWORD.into())
    }

    fn check_password(&self, passwords: &[Secret]) -> Result<(), Failure> {
        if passwords.first().is_some_and(|p| p.as_str() == PASSWORD) {
            Ok(())
        } else if self.behaviour == Behaviour::TooManyTries {
            Err(failure("Wrong password. Wait 30 seconds, then try again."))
        } else {
            Err(failure("Wrong password."))
        }
    }

    fn place_command(&self, args: &[String]) -> Result<Outcome, Failure> {
        match self.behaviour {
            Behaviour::DriveFails => {
                return Err(failure(
                    "Drive D: needs 355 GB of free space for this, and has 120 GB. Nothing was \
                     changed.",
                ));
            }
            Behaviour::FolderFails => {
                return Err(failure(
                    "Windows needs this folder, so it cannot have its own setting. Nothing was \
                     changed.",
                ));
            }
            _ => {}
        }
        let mut status = self.status.lock().unwrap();
        let mode = |text: &str| match text {
            "frozen" => DriveMode::Frozen,
            _ => DriveMode::AlwaysThawed,
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args[..] {
            ["folders", "add", path, to, ..] => {
                let id = 1 + status.folders.iter().map(|f| f.id).max().unwrap_or(0);
                status.folders.push(Folder {
                    id,
                    path: path.into(),
                    size_gb: Some(38),
                    mode: DriveMode::AlwaysThawed,
                    next_mode: mode(to),
                    prepared: true,
                    follows_drive: false,
                    cannot_change: None,
                    note: None,
                    old_files_gb: None,
                });
            }
            ["folders", "delete-copy", id, ..] => {
                status.old_copies.retain(|c| c.id.to_string() != id);
            }
            ["folders", "remove", id, ..] => status.folders.retain(|f| f.id.to_string() != id),
            [kind, job, id, ref rest @ ..] => {
                let drives = status
                    .drives
                    .iter_mut()
                    .filter(|d| d.letter.to_string() == id);
                for drive in drives.filter(|_| kind == "drives") {
                    if job == "clean" {
                        drive.old_files_gb = None;
                    } else {
                        drive.next_mode = mode(rest[0]);
                        drive.note =
                            (!drive.prepared).then(|| "Its files are being copied.".into());
                    }
                }
                let folders = status.folders.iter_mut().filter(|f| f.id.to_string() == id);
                for folder in folders.filter(|_| kind == "folders") {
                    if job == "clean" {
                        folder.old_files_gb = None;
                    } else {
                        folder.next_mode = mode(rest[0]);
                    }
                }
            }
            _ => {}
        }
        Ok(Outcome {
            ok: true,
            message: "The setting is saved.".into(),
            will_restart: false,
        })
    }

    fn password_command(&self, job: &str, passwords: &[Secret]) -> Result<Outcome, Failure> {
        thread::sleep(Duration::from_millis(300));
        if job != "reset" {
            self.check_password(passwords)?;
        }
        self.status.lock().unwrap().password_set = true;
        Ok(Outcome {
            ok: true,
            message: "The password is right.".into(),
            will_restart: false,
        })
    }
}

impl Backend for Demo {
    fn status(&self) -> Result<Status, Failure> {
        match self.behaviour {
            Behaviour::StatusHangs => hang(),
            Behaviour::StatusFails => Err(Failure {
                message: "A part of Rewind is missing. Copy all Rewind files into the same folder \
                          and try again."
                    .into(),
                detail: Some("C:\\Rewind\\rewind.exe\nThe system cannot find the file.".into()),
            }),
            _ => Ok(self.status.lock().unwrap().clone()),
        }
    }

    fn run(
        &self,
        args: &[String],
        passwords: &[Secret],
        progress: &mut dyn FnMut(String),
    ) -> Result<Outcome, Failure> {
        if args[0] == "password" {
            return self.password_command(&args[1], passwords);
        }
        if args[0] != "setup" {
            self.check_password(passwords)?;
        }
        progress("Checking this PC".into());
        thread::sleep(Duration::from_millis(50));
        if args[0] == "setup" {
            progress("Copying Windows: 34 %".into());
        }
        if self.behaviour == Behaviour::ActionHangs {
            hang();
        }
        if self.behaviour == Behaviour::SetupFails {
            return Err(failure(
                "124 GB of free space is needed for a 64 GB disk. There are 117 GB. A smaller \
                 disk fits: --size-gb 57.",
            ));
        }
        if self.behaviour == Behaviour::RestartFirst {
            return Err(failure(
                r#"C:\Games is still being moved. Wait until its files are copied and restart the PC. Then choose "Freeze PC" again."#,
            ));
        }
        if self.behaviour == Behaviour::ActionFails {
            return Err(Failure {
                message: "There is not enough free space to save the changes. Delete files you do \
                          not need, then try again."
                    .into(),
                detail: Some("CreateVirtualDisk: 0x80070070\nexit code: 1".into()),
            });
        }
        thread::sleep(Duration::from_millis(500));
        if matches!(args[0].as_str(), "drives" | "folders") {
            return self.place_command(args);
        }
        let will_restart = self.behaviour != Behaviour::NoRestart && args[0] != "uninstall";
        if args[0] == "uninstall" {
            *self.status.lock().unwrap() = status(Protection::NotInstalled);
        }
        Ok(Outcome {
            ok: true,
            message: "The parts are rebuilt.".into(),
            will_restart,
        })
    }

    fn run_as_administrator(&self, _: &[String]) -> Result<bool, Failure> {
        thread::sleep(Duration::from_millis(300));
        match self.behaviour {
            Behaviour::ActionFails => {
                Err(failure("Rewind could not prepare the original Windows."))
            }
            Behaviour::Refused => Ok(false),
            _ => Ok(true),
        }
    }

    fn is_administrator(&self) -> bool {
        self.is_administrator
    }

    fn open_as_administrator(&self, _: Option<&str>) -> Result<bool, Failure> {
        Ok(self.behaviour != Behaviour::Refused)
    }

    fn pick_folder(&self) -> Option<String> {
        Some(self.folder.into())
    }

    fn restart(&self) -> Result<(), Failure> {
        Ok(())
    }

    fn uptime(&self) -> Duration {
        self.uptime
    }

    fn caps_lock(&self) -> bool {
        self.caps_lock
    }

    fn tray_note_wanted(&self) -> bool {
        self.note
    }

    fn tray_note_seen(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_state_exists() {
        assert!(STATES.iter().all(|name| scene(name).is_some()));
        assert!(scene("nonsense").is_none());
    }
}
