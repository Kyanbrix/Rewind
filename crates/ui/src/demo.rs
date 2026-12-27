//! Made-up PCs for development and screenshots: `rewind-ui --demo <state>`.
//! The owner password of all of them is 123456.

use crate::{
    accounts::{Accounts, Administrator},
    model::{self, Action, Failure},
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
/// What `rewind.exe` says when a restart can fail.
const FULL: &str = "The disk is too full. After a restart Windows may not start. Make room before \
                    you restart this PC. Delete or move at least 24 GB of files from it, such as \
                    games in a folder that is never wiped.";
const GAMES: &str = r"C:\Program Files (x86)\Steam\steamapps\common";

pub const STATES: &[&str] = &[
    "not-installed",
    "setup-password",
    "frozen",
    "frozen-first",
    "frozen-warning",
    "problem-full",
    "setup-too-big",
    "setup-stopped",
    "setup-stopped-early",
    "setup-stopped-late",
    "unfinished",
    "unfinished-password",
    "error-stopped",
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
    "unprotected-full",
    "unprotected-full-home",
    "unprotected-damaged",
    "unprotected-damaged-home",
    "original-full",
    "confirm-discard-damaged",
    "freeze-damaged",
    "thawed-no-room",
    "frozen-not-clean",
    "thawed-not-locked",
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
    "forgot-menu",
    "forgot-menu-thawed",
    "forgot-menu-confirm",
    "forgot-menu-update",
    "forgot-menu-open",
    "no-password",
    "no-password-original",
    "no-password-menu",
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
    "setup-original",
    "setup-original-same",
    "setup-signin",
    "setup-signin-two",
    "setup-signin-wrong",
    "setup-signin-locked",
    "setup-original-refused",
    "setup-pin",
    "setup-pin-microsoft",
    "setup-no-administrator",
    "setup-confirm-accounts",
    "remove-password",
    "remove-password-wrong",
    "confirm-remove-keeps",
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
    /// `rewind.exe` ends without an answer, before it changed anything.
    Stops,
    StopsHalfway,
    /// Freezing checks the changes first.
    FindsDamage,
    /// Everything is there already except what Windows starts.
    StopsLate,
    /// Removing an unfinished setup needs the owner password.
    AsksPassword,
    /// The question of Windows for an administrator.
    Refused,
    /// `rewind.exe` refuses one of the passwords for the original Windows with these words.
    Refuses(&'static str),
}

pub struct Demo {
    accounts: Option<Accounts>,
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
        "not-installed" | "setup-no-administrator" => (NotInstalled, Normal, Start::Home),
        "setup-original" | "setup-original-same" => (
            NotInstalled,
            Normal,
            Start::Password(PasswordPage::Original),
        ),
        "setup-signin" | "setup-signin-two" => {
            (NotInstalled, Normal, Start::Password(PasswordPage::SignIn))
        }
        "setup-pin" | "setup-pin-microsoft" => {
            (NotInstalled, Normal, Start::Password(PasswordPage::Pin))
        }
        "setup-signin-wrong" => (
            NotInstalled,
            Refuses("The Windows password of \"Owner\" is wrong. Nothing was changed."),
            Start::Run(Action::Setup),
        ),
        "setup-signin-locked" => (
            NotInstalled,
            Refuses(
                "Windows does not allow \"Owner\" to sign in. The account is locked. Wait 10 \
                 minutes, then try again. Nothing was changed.",
            ),
            Start::Run(Action::Setup),
        ),
        "setup-original-refused" => (
            NotInstalled,
            Refuses(
                "The new password for the original Windows was not accepted. This Windows wants at \
                 least 8 characters. Nothing was changed.",
            ),
            Start::Run(Action::Setup),
        ),
        "setup-confirm-accounts" => (NotInstalled, Normal, Start::Confirm(Action::Setup)),
        "remove-password" => (Original, Normal, Start::Password(PasswordPage::Remove)),
        "remove-password-wrong" => (
            Original,
            Refuses("The password for the original Windows is wrong. Nothing was changed."),
            Start::Run(Action::Remove),
        ),
        "confirm-remove-keeps" => (Original, Normal, Start::Confirm(Action::Remove)),
        "setup-password" => (NotInstalled, Normal, Start::Password(PasswordPage::Create)),
        "frozen" | "frozen-first" | "frozen-warning" | "signin-frozen" | "signin-caps"
        | "no-password" | "no-password-menu" => (Frozen, Normal, Start::Home),
        "thawed" | "thawed-note" | "signin-thawed" => (Thawed, Normal, Start::Home),
        "finishing" => (Finishing, Normal, Start::Home),
        "original"
        | "original-thawed"
        | "original-full"
        | "signin-original"
        | "no-password-original" => (Original, Normal, Start::Home),
        "unprotected"
        | "unprotected-signin"
        | "unprotected-home"
        | "unprotected-unknown"
        | "unprotected-full"
        | "unprotected-full-home"
        | "unprotected-damaged"
        | "unprotected-damaged-home" => (Problem, Normal, Start::Home),
        "unprotected-restart" => (Problem, Normal, Start::Confirm(Action::Restart)),
        "problem" | "problem-warning" | "problem-full" | "problem-thawed" | "getting-ready" => {
            (Problem, Normal, Start::Home)
        }
        "checking" => (Frozen, StatusHangs, Start::Home),
        "missing" => (Frozen, StatusFails, Start::Home),
        "signin-wrong" => (Frozen, Normal, Start::SignIn("654321")),
        "signin-wait" => (Frozen, TooManyTries, Start::SignIn("654321")),
        "signed-out" => (Thawed, Normal, Start::SignedOut),
        "forgot" | "forgot-menu" => (Frozen, Normal, Start::Forgot),
        "forgot-menu-thawed" => (Thawed, Normal, Start::Forgot),
        "forgot-menu-confirm" => (Frozen, Normal, Start::Confirm(Action::Menu)),
        "forgot-menu-update" => (
            Frozen,
            Refuses(
                "Something else is waiting for the next start, such as an update of Windows. \
                 Restart this PC first, then try again.",
            ),
            Start::Run(Action::Menu),
        ),
        "forgot-menu-open" => (
            Frozen,
            Refuses(
                "Everybody could use the original Windows, so the menu is not shown. These \
                 accounts have no password: Shop.",
            ),
            Start::Run(Action::Menu),
        ),
        "forgot-confirm" => (Frozen, Normal, Start::Confirm(Action::Rescue)),
        "forgot-refused" => (Frozen, Refused, Start::Run(Action::Rescue)),
        "forgot-error" => (Frozen, ActionFails, Start::Run(Action::Rescue)),
        "change-password" => (Frozen, Normal, Start::Password(PasswordPage::Change)),
        "new-password" => (Original, Normal, Start::Password(PasswordPage::Reset)),
        "setup-too-big" => (NotInstalled, SetupFails, Start::Run(Action::Setup)),
        "setup-stopped" => (NotInstalled, StopsHalfway, Start::Run(Action::Setup)),
        "setup-stopped-early" => (NotInstalled, Stops, Start::Run(Action::Setup)),
        "setup-stopped-late" => (NotInstalled, StopsLate, Start::Run(Action::Setup)),
        "unfinished" => (Problem, Normal, Start::Home),
        "unfinished-password" => (Problem, AsksPassword, Start::AsksPassword),
        "error-stopped" => (Thawed, Stops, Start::Run(Action::Freeze)),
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
        "frozen-not-clean" => (Problem, Normal, Start::Home),
        "thawed-no-room" => (Problem, Normal, Start::Home),
        "thawed-not-locked" => (Thawed, Normal, Start::Home),
        "freeze-damaged" => (Thawed, FindsDamage, Start::Run(Action::Freeze)),
        "confirm-discard-damaged" => (Problem, Normal, Start::Confirm(Action::Discard)),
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
    let mut status = if name.starts_with("unfinished") {
        unfinished()
    } else {
        status(protection)
    };
    let installed = protection != NotInstalled;
    if name.starts_with("unprotected") || name == "confirm-discard-damaged" {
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
        "remove-password" | "remove-password-wrong" | "confirm-remove-keeps" => {
            status.original_password_set = true;
        }
        name if name.starts_with("forgot-menu") => status.start_menu = true,
        "setup-too-big" => status.free_gb = 117,
        "frozen-first" => (status.can_roll_back, status.layer_count) = (false, 1),
        "original-thawed" => next_is_thawed(&mut status),
        "frozen-not-clean" => {
            status.problem = Some(
                "The next restart may not be clean. The changes could not be locked in, and there \
                 is no room to go back to them. 53 GB of free space is needed on the real disk, \
                 and there are 9 GB. Delete or move at least 44 GB of files from it, such as games \
                 in a folder that is never wiped. Then restart this PC. Why the freeze \
                 failed: Windows did not find the disk with these changes healthy."
                    .into(),
            );
        }
        "thawed-no-room" => {
            next_is_thawed(&mut status);
            status.booted = Booted::Layer(3);
            status.problem = Some(
                "The space for the thawed changes is not reserved. There is no room for it on the \
                 real disk. Delete the changes, make room, and thaw again."
                    .into(),
            );
        }
        "thawed-not-locked" => {
            status.warning = Some(
                "\"Freeze PC\" did not work, so this PC is THAWED again. Your changes are still \
                 there. The disk is full. After that is solved, freeze this PC again. Or delete \
                 the changes to go back to the last frozen state."
                    .into(),
            );
        }
        "original-full" => {
            next_is_thawed(&mut status);
            status.warning = Some(FULL.into());
        }
        _ if name.starts_with("unprotected-full") || name.contains("d-damaged") => {
            next_is_thawed(&mut status);
            let damaged = if name.contains("-damaged") {
                "The changes since the last thaw are damaged. The disk was full, so Windows could \
                 not save everything. "
            } else {
                ""
            };
            let before = status.problem.take().unwrap_or_default();
            status.problem = Some(format!("{before} {damaged}{FULL}"));
        }
        "problem-thawed" => {
            next_is_thawed(&mut status);
            status.problem =
                Some("Changes are not kept yet. Restart the PC to finish thawing.".into());
        }
        "no-password" | "no-password-original" => status.password_set = false,
        "no-password-menu" => (status.password_set, status.start_menu) = (false, true),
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
        || (name.starts_with("unprotected") && !name.ends_with("-home"))
        || matches!(name, "signed-out" | "new-password")
        || name.starts_with("unfinished");
    let seconds = if name == "getting-ready" { 20 } else { 3600 };
    Some((
        Demo {
            accounts: accounts(name),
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
                    | "unprotected-full"
                    | "unprotected-damaged"
            ),
            folder: GAMES,
        },
        start,
    ))
}

/// Only for the states that show it. The others are PCs with an older `rewind.exe`.
fn accounts(name: &str) -> Option<Accounts> {
    let administrator = |name: &str, microsoft| Administrator {
        name: name.into(),
        microsoft,
    };
    let owner = administrator("Owner", name == "setup-pin-microsoft");
    let shows_it = name.starts_with("setup-original")
        || name.starts_with("setup-signin")
        || name.starts_with("setup-pin")
        || name == "setup-confirm-accounts";
    match name {
        "setup-no-administrator" => Some(Accounts {
            problem: Some(
                "This Windows has no account that can sign in as an administrator. Make one in \
                 Settings > Accounts, with a password that you know."
                    .into(),
            ),
            ..Default::default()
        }),
        "setup-signin-two" => Some(Accounts {
            open: vec!["Shop".into()],
            ask_new: true,
            ask_current: vec![owner, administrator("Maria", true)],
            ..Default::default()
        }),
        _ => shows_it.then(|| Accounts {
            open: vec!["Shop".into()],
            signs_in: Some("Shop".into()),
            ask_new: true,
            ask_current: vec![owner],
            problem: None,
        }),
    }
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
        original_password_set: false,
        start_menu: false,
        drives: vec![drive('D', "Games", 465, 120)],
        folders: vec![],
        old_copies: vec![],
    }
}

/// What `rewind.exe` says after a setup that crashed.
fn unfinished() -> Status {
    let reason = "The setup of Rewind did not finish. Run uninstall, then setup again.";
    Status {
        protection: Protection::Problem,
        problem: Some(reason.into()),
        drives: vec![],
        ..status(Protection::NotInstalled)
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
        ..Default::default()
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
        } else if passwords.first().is_none_or(Secret::is_empty) {
            Err(Failure {
                asks_password: true,
                ..failure("No password was given.")
            })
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
                ..Default::default()
            }),
            _ => Ok(self.status.lock().unwrap().clone()),
        }
    }

    fn accounts(&self) -> Result<Option<Accounts>, Failure> {
        Ok(self.accounts.clone())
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
        let is_unfinished = model::is_unfinished(&self.status.lock().unwrap());
        let is_free = is_unfinished && self.behaviour != Behaviour::AsksPassword;
        if !matches!(args[0].as_str(), "setup" | "menu") && !is_free {
            self.check_password(passwords)?;
        }
        progress("Checking this PC".into());
        thread::sleep(Duration::from_millis(50));
        if args[0] == "setup" {
            progress("Copying Windows: 34 %".into());
        }
        if let Behaviour::Refuses(words) = self.behaviour {
            return Err(failure(words));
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
        let left_behind = match self.behaviour {
            _ if args[0] == "uninstall" => None,
            Behaviour::Stops => Some(None),
            Behaviour::StopsHalfway => Some(Some(unfinished())),
            Behaviour::StopsLate => Some(Some(status(Protection::Original))),
            _ => None,
        };
        if let Some(left_behind) = left_behind {
            if let Some(status) = left_behind {
                *self.status.lock().unwrap() = status;
            }
            return Err(Failure {
                message: model::STOPPED.into(),
                detail: Some("exit code: 0xc0000005".into()),
                ..Default::default()
            });
        }
        if self.behaviour == Behaviour::FindsDamage {
            let words = "The changes since the last thaw are damaged. Delete them, or freeze \
                         again to check them once more.";
            let mut status = self.status.lock().unwrap();
            status.protection = Protection::Problem;
            status.problem = Some(words.into());
            return Err(failure(words));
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
                ..Default::default()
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

    fn restart(&self, _: bool) -> Result<(), Failure> {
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
