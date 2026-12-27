//! What the window says and offers for each state, and how answers from `rewind.exe` are read.
//! Nothing here draws or runs anything. The words come from `docs/ux.md`.

use crate::places::{self, PlaceJob};
use rewind_core::{
    status::{Outcome, Protection, Status},
    types::{BootTarget, Booted},
};
use serde::de::DeserializeOwned;
use std::{borrow::Cow, time::Duration};

/// The service needs a moment at every start of Windows. A problem before this is not shown yet.
const GETTING_READY: Duration = Duration::from_secs(120);
/// The same while the service still works on the next start. On Windows 10 it can wait 3 minutes for
/// a virtual disk to close.
const NEXT_START: Duration = Duration::from_secs(5 * 60);
const NEXT_START_WORDS: &str = "The next clean start is not ready yet";

/// What the band, the chip and the tray show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Frozen,
    Thawed,
    Saving,
    NotSetUp,
    Original,
    /// The original Windows, and nobody asked for it.
    Unprotected,
    /// A setup that stopped halfway. The original Windows still runs.
    Unfinished,
    Problem,
    Unknown,
    Checking,
    GettingReady,
    Restarting,
}

fn getting_ready(status: &Status) -> Duration {
    let problem = status.problem.as_deref().unwrap_or_default();
    if problem.starts_with(NEXT_START_WORDS) {
        NEXT_START
    } else {
        GETTING_READY
    }
}

pub type StatusResult = Result<Status, Failure>;

impl State {
    /// `None` before the first check has finished. `uptime` is since Windows started.
    pub fn now(status: Option<&StatusResult>, uptime: Duration) -> Self {
        match status {
            None => State::Checking,
            Some(Err(_)) => State::Unknown,
            Some(Ok(status)) => match status.protection {
                Protection::NotInstalled => State::NotSetUp,
                Protection::Frozen => State::Frozen,
                Protection::Thawed => State::Thawed,
                Protection::Finishing => State::Saving,
                Protection::Original => State::Original,
                // Waiting does not change these three.
                Protection::Problem if is_unfinished(status) => State::Unfinished,
                Protection::Problem if is_original(status) => State::Unprotected,
                Protection::Problem if is_too_full(status) => State::Problem,
                Protection::Problem if uptime < getting_ready(status) => State::GettingReady,
                Protection::Problem => State::Problem,
            },
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            State::Frozen => "FROZEN",
            State::Thawed => "THAWED",
            State::Saving => "SAVING",
            State::NotSetUp | State::Unfinished => "NOT SET UP",
            State::Original | State::Unprotected => "ORIGINAL",
            State::Problem => "PROBLEM",
            State::Unknown => "UNKNOWN",
            State::Checking | State::GettingReady => "CHECKING",
            State::Restarting => "RESTARTING",
        }
    }

    pub fn line(self) -> &'static str {
        match self {
            State::Frozen => "Customers can use this PC.",
            State::Thawed | State::Problem => "Do not let customers use this PC.",
            State::Saving | State::Restarting => "Do not switch off this PC.",
            State::NotSetUp => "Rewind is not set up on this PC.",
            State::Unprotected => "This PC is not protected. Do not let customers use it.",
            State::Unfinished => "Setup did not finish. This PC is not protected.",
            State::Original => "This is the original Windows. Not for customers.",
            State::Unknown => "Do not let customers use this PC yet.",
            State::Checking => "Please wait.",
            State::GettingReady => "Rewind is getting ready.",
        }
    }

    /// How long to wait before looking again.
    pub fn recheck(self) -> Duration {
        Duration::from_secs(match self {
            State::Checking | State::GettingReady => 5,
            State::Saving | State::Problem => 10,
            _ => 30,
        })
    }
}

/// The chip and the sentence of the "After restart" strip.
pub type Next = (State, &'static str);

/// `None` where nothing useful can be said.
pub fn after_restart(status: &Status) -> Next {
    let next = match status.next_boot {
        Some(BootTarget::Session(_)) => State::Frozen,
        Some(BootTarget::Layer(_)) => State::Thawed,
        Some(BootTarget::Original) => State::Original,
        None => State::Unknown,
    };
    match (status.protection, next) {
        (Protection::NotInstalled, _) => (State::NotSetUp, "Nothing is wiped."),
        (Protection::Finishing, _) => (
            State::Frozen,
            "The PC restarts by itself. Your changes are kept.",
        ),
        _ if is_damaged(status) => (
            State::Unknown,
            "Windows may not start. Delete the changes first.",
        ),
        _ if is_too_full(status) => (State::Unknown, "Windows may not start. Make room first."),
        _ if is_not_clean(status) => (
            State::Unknown,
            "The restart may not be clean. Make room first.",
        ),
        (_, State::Unknown) => (next, "Rewind cannot tell what happens."),
        (_, State::Original) => (next, "The original Windows starts."),
        (Protection::Frozen, State::Frozen) => {
            (next, "All changes since the last start are wiped.")
        }
        (Protection::Thawed, State::Thawed) => (next, "Stays THAWED. All changes are kept."),
        (Protection::Original, State::Frozen) => (next, "The Windows for customers starts."),
        (Protection::Original, _) => (next, "The Windows for customers starts. Changes are kept."),
        (Protection::Problem, State::Frozen) => (next, "Rewind tries to start FROZEN."),
        (_, State::Frozen) => (next, "Customers can use it after that."),
        (_, _) => (next, "Changes are kept after that."),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Setup,
    Thaw,
    Freeze,
    Discard,
    RollBack,
    /// A normal restart by Windows, without `rewind.exe`.
    Restart,
    /// Start the original Windows once.
    Original,
    /// The same for an owner who forgot the password. Needs a Windows administrator instead.
    Rescue,
    /// The same on a PC where the menu of Windows shows the original, which has its own password.
    Menu,
    Repair,
    Remove,
    /// Something about a drive or a folder.
    Place(PlaceJob),
}

/// What the owner chose on the setup screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupChoices {
    /// `None` lets Rewind choose.
    pub size_gb: Option<u64>,
    pub keep_outside: Vec<String>,
    pub freeze_drives: Vec<char>,
    pub freeze_folders: Vec<String>,
    /// The folder to add to the list after setup.
    pub added: String,
    /// The administrator whose password setup checks before it changes anything.
    pub check_account: Option<String>,
}

impl Action {
    /// The command for `rewind.exe`, or `None` if Windows does it alone.
    pub fn args(self, setup: &SetupChoices) -> Option<Vec<String>> {
        let mut args: Vec<String> = match self {
            Action::Setup => vec!["setup".into()],
            Action::Thaw => vec!["thaw".into()],
            Action::Freeze => vec!["freeze".into()],
            Action::Discard => vec!["discard".into()],
            Action::RollBack => vec!["rollback".into()],
            Action::Restart => return None,
            Action::Original => vec!["original".into()],
            Action::Rescue => return Some(vec!["original".into(), "--json".into()]),
            Action::Menu => return Some(vec!["menu".into(), "--json".into()]),
            Action::Repair => vec!["repair".into()],
            Action::Remove => vec!["uninstall".into(), "--yes".into()],
            Action::Place(job) => job.args(&setup.added),
        };
        if self == Action::Setup {
            if let Some(size) = setup.size_gb {
                args.extend(["--size-gb".into(), size.to_string()]);
            }
            for folder in &setup.keep_outside {
                args.extend(["--keep-outside".into(), folder.clone()]);
            }
            for drive in &setup.freeze_drives {
                args.extend(["--freeze-drive".into(), drive.to_string()]);
            }
            for folder in &setup.freeze_folders {
                args.extend(["--freeze-folder".into(), folder.clone()]);
            }
            if let Some(name) = &setup.check_account {
                // In one piece, because a name can start with a dash.
                args.push(format!("--check-account={name}"));
            }
            args.push("--yes".into());
        }
        Some(with_password(args))
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Setup => "Start setup",
            Action::Thaw => "Thaw PC",
            Action::Freeze => "Freeze PC",
            Action::Discard => "Delete changes",
            Action::RollBack => "Undo last update",
            Action::Restart => "Restart PC",
            Action::Original => "Start the original Windows",
            Action::Rescue => "Restart to the original Windows",
            // Not "start menu", which is something else in Windows.
            Action::Menu => "Restart and show the menu",
            Action::Repair => "Repair Rewind",
            Action::Remove => "Remove Rewind",
            Action::Place(_) => "Drives and folders",
        }
    }

    pub fn description(self, now: Protection) -> &'static str {
        match self {
            Action::Setup => "",
            Action::Thaw => {
                "To install or update games and Windows. The PC restarts. After that, changes are \
                 kept."
            }
            Action::Freeze => {
                "Saves your changes. The PC restarts by itself, then customers can use it."
            }
            Action::Discard => "Undo everything since you thawed this PC, then freeze it.",
            Action::RollBack => "Use this if the last update causes problems.",
            Action::Restart if now == Protection::Problem => "Try this first.",
            Action::Restart => "Use this when you are done here.",
            Action::Original => "To repair or remove Rewind, or to set a new password.",
            Action::Rescue | Action::Menu | Action::Place(_) => "",
            Action::Repair if now == Protection::Problem => {
                "Use this if the warning comes back after a restart."
            }
            Action::Repair => "Use this if the Windows for customers does not start.",
            Action::Remove => "Customers\u{2019} changes will not be wiped any more.",
        }
    }

    /// The same, but with a full disk or damaged changes some things need other words.
    pub fn description_for(self, status: &Status) -> &'static str {
        match self {
            Action::Discard if is_damaged(status) => {
                "Everything since the last thaw is lost. The version before it is still there."
            }
            Action::Discard if is_too_full(status) => {
                "This makes room, but everything since the last thaw is lost."
            }
            Action::Freeze if is_damaged(status) => {
                "Checks the changes again. Copy your own files to another drive first."
            }
            Action::Discard if urgent(status).is_some() => {
                "Everything since the last thaw is lost. Then make room and thaw again."
            }
            Action::Freeze if urgent(status).is_some() => "Use this to keep the changes.",
            Action::Restart if needs_room(status) => "Only after you have made room.",
            _ => self.description(status.protection),
        }
    }

    pub fn running_title(self) -> &'static str {
        match self {
            Action::Setup => "Setting up Rewind",
            Action::Thaw => "Preparing to thaw",
            Action::Freeze => "Saving changes",
            Action::Discard => "Deleting changes",
            Action::RollBack => "Undoing the last update",
            Action::Restart => "Restarting this PC",
            Action::Original | Action::Rescue => "Preparing the original Windows",
            Action::Menu => "Preparing the menu",
            Action::Repair => "Repairing Rewind",
            Action::Remove => "Removing Rewind",
            Action::Place(job) => job.running_title(),
        }
    }

    pub fn cannot_undo(self) -> bool {
        matches!(
            self,
            Action::Discard
                | Action::RollBack
                | Action::Remove
                | Action::Place(PlaceJob::Clean(_) | PlaceJob::DeleteCopy(_))
        )
    }

    /// What the strip shows while this is asked and done.
    pub fn after(self, status: &Status) -> Next {
        const READY: &str = "Customers can use it after that.";
        match self {
            Action::Restart | Action::Place(_) => after_restart(status),
            Action::Thaw => (State::Thawed, "Changes are kept after that."),
            // Repair keeps changes that are not saved yet.
            Action::Repair if has_unsaved_layer(status) => {
                (State::Thawed, "Changes are kept after that.")
            }
            Action::Original | Action::Rescue => (State::Original, "The original Windows starts."),
            Action::Menu => (
                after_restart(status).0,
                "A menu comes first. This starts if you choose nothing.",
            ),
            Action::Remove => (State::NotSetUp, "Nothing is wiped."),
            Action::Setup
            | Action::Freeze
            | Action::Discard
            | Action::RollBack
            | Action::Repair => (State::Frozen, READY),
        }
    }

    /// `None` for a drive or folder that is gone.
    pub fn confirmation(self, status: &Status, folder: &str) -> Option<Confirmation> {
        let now = status.protection;
        const SINCE_START: &str = "Everything done on this PC since it started, also open work.";
        let frozen = now == Protection::Frozen;
        let (title, lost, then, confirm) = match self {
            Action::Place(job) => return job.confirmation(status, folder),
            Action::Setup => (
                "Set up Rewind now?",
                None,
                "Rewind copies this Windows. This can take an hour or more. Do not use this PC or \
                 switch it off. It restarts when it is done, and then it is FROZEN.",
                "Start setup",
            ),
            Action::Thaw => (
                "Thaw this PC?",
                Some(SINCE_START),
                "The PC restarts now and is THAWED. Changes are kept until you freeze it. Do not \
                 let customers use it during that time.",
                "Restart and thaw",
            ),
            Action::Freeze => (
                "Save changes and freeze this PC?",
                None,
                "Close all programs first. The PC restarts by itself, maybe more than once. Do \
                 not switch it off. When you see FROZEN, customers can use it.",
                "Restart and freeze",
            ),
            Action::Discard => (
                "Delete the changes and freeze this PC?",
                Some(
                    "Everything you installed or changed since you thawed this PC. You cannot \
                     undo this.",
                ),
                "The PC restarts now and is FROZEN.",
                "Delete changes",
            ),
            Action::RollBack => (
                "Undo the last update?",
                Some(
                    "Everything you installed or changed the last time this PC was THAWED. You \
                     cannot undo this.",
                ),
                "The PC restarts now and is FROZEN, as it was before that update.",
                "Undo update",
            ),
            Action::Restart => (
                "Restart this PC now?",
                None,
                "Close all programs first.",
                "Restart",
            ),
            Action::Rescue => (
                "Restart to the original Windows?",
                frozen.then_some(SINCE_START),
                "Windows asks for an administrator first. Then the PC restarts one time into the \
                 original Windows. Open Rewind there and choose “Set a new password”.",
                "Restart",
            ),
            Action::Menu => (
                "Restart and show the menu?",
                frozen.then_some(SINCE_START),
                "Close all programs first. After the restart you have 10 seconds to choose \
                 “Original Windows (owner only)” in the menu.",
                "Restart",
            ),
            Action::Original => (
                "Start the original Windows?",
                frozen.then_some(SINCE_START),
                "The PC restarts one time into the original Windows. Changes there are kept, so \
                 it is not for customers. To come back, restart the PC.",
                "Restart",
            ),
            Action::Repair => (
                "Repair Rewind?",
                None,
                "This rebuilds the parts that start the Windows for customers. Your saved updates \
                 stay. The PC restarts when it is done.",
                "Start repair",
            ),
            Action::Remove => (
                "Remove Rewind from this PC?",
                Some(
                    "The Windows for customers, with all programs, updates and files in it. You \
                     cannot undo this.",
                ),
                "The original Windows stays, and so do the folders you chose to keep. After this, \
                 changes by customers are not wiped any more.",
                "Remove Rewind",
            ),
        };
        let mut lost: Option<Cow<str>> = lost.map(Into::into);
        if let (Action::RollBack, Some(lost)) = (self, &mut lost)
            && places::has_frozen(status)
        {
            *lost += " FROZEN drives and folders also go back to how they were before that \
                      update, but never to before you last set them to FROZEN.";
        }
        let restarts = !matches!(self, Action::Setup | Action::Place(_));
        let then = if self == Action::Discard && is_too_full(status) {
            "This makes room on the disk. If there is enough then, the PC restarts now and is \
             FROZEN."
                .into()
        } else if restarts && is_too_full(status) {
            format!(
                "The disk is too full. After a restart Windows may not start. Make room first.\n\n\
                 {then}"
            )
            .into()
        } else if self == Action::Restart && is_not_clean(status) {
            format!("The restart may not be clean. Make room on the disk first.\n\n{then}").into()
        } else {
            then.into()
        };
        Some(Confirmation {
            title: title.into(),
            lost,
            then,
            confirm,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub title: Cow<'static, str>,
    /// What the owner loses by going on. `None` if nothing is lost.
    pub lost: Option<Cow<'static, str>>,
    pub then: Cow<'static, str>,
    pub confirm: &'static str,
}

/// The actions on the main screen, most likely one first.
pub fn offered(status: &Status) -> Vec<Action> {
    let roll_back = status.can_roll_back.then_some(Action::RollBack);
    let discard = has_unsaved_layer(status).then_some(Action::Discard);
    let actions = match status.protection {
        Protection::NotInstalled | Protection::Finishing => [None; 4],
        Protection::Frozen => [Some(Action::Thaw), roll_back, None, None],
        Protection::Thawed => [Some(Action::Freeze), Some(Action::Discard), None, None],
        // A restart would fail, and both of these make room.
        _ if is_original(status) && urgent(status).is_some() => [discard, roll_back, None, None],
        // Repair, discard and roll back work from here when the usual Windows does not start.
        _ if is_original(status) => [
            Some(Action::Restart),
            Some(Action::Repair),
            discard,
            roll_back,
        ],
        // The thawed Windows still runs. A new check can pass.
        _ if is_damaged(status) => [Some(Action::Discard), Some(Action::Freeze), None, None],
        // A restart changes nothing about it.
        _ if find_urgent(status, NOT_RESERVED).is_some() && !is_too_full(status) => {
            [Some(Action::Discard), Some(Action::Freeze), None, None]
        }
        _ if is_not_clean(status) && !is_too_full(status) => {
            [Some(Action::Restart), None, None, None]
        }
        // The next start may fail, so nothing leads to a restart first.
        _ if is_too_full(status) => [discard, roll_back, Some(Action::Restart), None],
        _ => [Some(Action::Restart), discard, roll_back, None],
    };
    actions.into_iter().flatten().collect()
}

/// `rewind.exe` refuses to repair or remove anywhere but in the original Windows.
pub fn more_actions(status: &Status) -> &'static [Action] {
    match status.protection {
        Protection::NotInstalled | Protection::Finishing => &[],
        _ if is_original(status) => &[Action::Repair, Action::Remove],
        _ => &[Action::Original],
    }
}

/// `rewind.exe` says it in words only.
pub fn is_too_full(status: &Status) -> bool {
    find_urgent(status, TOO_FULL).is_some()
}

/// A freeze failed, and there is not enough room to go back to THAWED either.
fn is_not_clean(status: &Status) -> bool {
    find_urgent(status, NOT_CLEAN).is_some()
}

/// Making room comes before anything else, also before a restart.
pub fn needs_room(status: &Status) -> bool {
    !is_damaged(status) && (is_too_full(status) || is_not_clean(status))
}

/// The full disk has damaged what was changed since the last thaw, so Windows cannot start from it.
pub fn is_damaged(status: &Status) -> bool {
    find_urgent(status, DAMAGED).is_some()
}

const TOO_FULL: &str = "The disk is too full.";
const DAMAGED: &str = "The changes since the last thaw are damaged.";
/// Without the second sentence, the reason is another one, and a restart is the right answer.
const NOT_CLEAN: &str =
    "The next restart may not be clean. The changes could not be locked in, and there is no room";
/// Only while the PC is THAWED. What is changed now can be lost later.
const NOT_RESERVED: &str = "The space for the thawed changes is not reserved. There is no room";
/// A freeze failed after the restart, and the PC went back to THAWED by itself.
const NOT_LOCKED: &str = "\"Freeze PC\" did not work";

/// The text from this sentence on. What comes before it can be the advice to restart, which is
/// wrong then. Somebody who asked for the original Windows gets it as a warning.
fn find_urgent<'a>(status: &'a Status, sentence: &str) -> Option<&'a str> {
    let text = match status.protection {
        Protection::Problem => status.problem.as_deref(),
        Protection::Original => status.warning.as_deref(),
        _ => None,
    }?;
    text.find(sentence).map(|start| &text[start..])
}

/// What has to be done before anything else, in the words of `rewind.exe`.
pub fn urgent(status: &Status) -> Option<&str> {
    [DAMAGED, TOO_FULL, NOT_CLEAN, NOT_RESERVED]
        .into_iter()
        .find_map(|sentence| find_urgent(status, sentence))
}

/// A setup that stopped halfway, or a removal that did. `rewind.exe` says it in words only.
pub fn is_unfinished(status: &Status) -> bool {
    let problem = status.problem.as_deref().unwrap_or_default();
    status.protection == Protection::Problem
        && status.booted == Booted::Original
        && problem.starts_with("The setup of Rewind did not finish")
}

/// Setup puts everything back when it fails, but not after this failure.
pub fn leaves_unfinished(setup: &Failure) -> bool {
    setup.message == STOPPED
        || (setup.message).starts_with("Setup failed, and putting everything back failed too")
}

/// Rewind reports a problem if nobody asked for the original Windows.
pub fn is_original(status: &Status) -> bool {
    match status.protection {
        Protection::Original => true,
        Protection::Problem => status.booted == Booted::Original,
        _ => false,
    }
}

/// The PC is THAWED, or will be at the next start.
fn has_unsaved_layer(status: &Status) -> bool {
    matches!(status.next_boot, Some(BootTarget::Layer(_)))
}

pub fn heading(status: &Status) -> &'static str {
    match status.protection {
        Protection::Problem if is_original(status) => {
            "The Windows for customers did not start. This is the original Windows."
        }
        Protection::NotInstalled => "Rewind is not set up on this PC.",
        Protection::Frozen if status.warning.is_some() => "Ready for customers.",
        Protection::Frozen => "Ready for customers. You do not need to do anything.",
        Protection::Thawed
            if (status.warning.as_deref()).is_some_and(|text| text.contains(NOT_LOCKED)) =>
        {
            "Your changes are not frozen yet."
        }
        Protection::Thawed => "Finished installing and updating? Freeze this PC.",
        Protection::Finishing => "Saving your changes. This can take a few minutes.",
        Protection::Original => "Restart to go back to the Windows for customers.",
        Protection::Problem => "This PC needs a check.",
    }
}

/// Layer 0 is the first copy of Windows, and a thawed layer is not saved yet.
pub fn saved_updates(status: &Status) -> u32 {
    let not_updates = 1 + u32::from(has_unsaved_layer(status));
    status.layer_count.saturating_sub(not_updates)
}

// Password

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordJob {
    Check,
    Change,
    /// For a forgotten password. Works only in the original Windows.
    Reset,
}

impl PasswordJob {
    pub fn args(self) -> Vec<String> {
        let job = match self {
            PasswordJob::Check => "check",
            PasswordJob::Change => "change",
            PasswordJob::Reset => "reset",
        };
        with_password(vec!["password".into(), job.into()])
    }
}

/// The password itself goes to standard input. Arguments can be read by every user of the PC.
fn with_password(mut args: Vec<String>) -> Vec<String> {
    args.extend(["--password-stdin".into(), "--json".into()]);
    args
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewPasswordProblem {
    TooShort,
    NotTheSame,
    /// The password for the original Windows is the way out when the other one is forgotten.
    SameAsRewind,
}

impl NewPasswordProblem {
    pub fn text(self) -> &'static str {
        match self {
            NewPasswordProblem::TooShort => "Use at least 6 characters.",
            NewPasswordProblem::NotTheSame => "The two passwords are not the same.",
            NewPasswordProblem::SameAsRewind => {
                "Not the Rewind password: if you forget it, you need this one."
            }
        }
    }
}

pub fn check_new_password(new: &str, again: &str) -> Result<(), NewPasswordProblem> {
    if new.chars().count() < 6 {
        Err(NewPasswordProblem::TooShort)
    } else if new != again {
        Err(NewPasswordProblem::NotTheSame)
    } else {
        Ok(())
    }
}

/// Before setup there is nothing to protect yet.
pub fn needs_password(status: &Status) -> bool {
    status.protection != Protection::NotInstalled
}

/// Why a password was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Wrong,
    Wait(Duration),
    /// It needs one, and none was typed.
    Empty,
    Other(Failure),
}

/// `rewind.exe` decides about passwords and says why in its message.
pub fn refused(failure: Failure) -> Refused {
    if failure.asks_password {
        return Refused::Empty;
    }
    let message = failure.message.to_lowercase();
    let mut words = message.split_whitespace();
    while let Some(word) = words.next() {
        if word == "wait"
            && let Some(seconds) = words.next().and_then(|n| n.parse().ok())
            && words.next().is_some_and(|unit| unit.starts_with("second"))
        {
            return Refused::Wait(Duration::from_secs(seconds));
        }
    }
    if message.contains("wrong password") {
        Refused::Wrong
    } else if message.contains("no password was given") {
        Refused::Empty
    } else {
        Refused::Other(failure)
    }
}

const EVERYBODY: &str = "Everybody could use the original Windows, so the menu is not shown.";

/// Why `rewind.exe` does not show the menu, for somebody who does not have the owner password. The
/// other reasons are plain words already.
pub fn menu_refusal(message: &str) -> Cow<'_, str> {
    const ONLY_OWNER: &str = "Only somebody who knows the owner password can change that. For an \
                              emergency, see the owner’s guide.";
    let starts = |words: &str| message.starts_with(words);
    if starts("This PC is saving changes") {
        "This PC is saving changes. Wait until you see FROZEN, then try again.".into()
    } else if starts("Something else is waiting for the next start") {
        "Windows has to finish something first, such as an update. Restart this PC from the Start \
         menu, then try again."
            .into()
    } else if let Some(open) = message.strip_prefix(EVERYBODY) {
        let why = "Customers could use the original Windows, so the menu is not shown.";
        format!("{why}{open} {ONLY_OWNER}").into()
    } else if starts("Setup did not finish closing the original Windows") {
        let why = "Setup did not finish, and customers could use the original Windows. So the menu \
                   is not shown.";
        format!("{why} {ONLY_OWNER}").into()
    } else {
        message.into()
    }
}

/// Whether typing the password again helps.
pub fn is_about_password(failure: &Failure) -> bool {
    !matches!(refused(failure.clone()), Refused::Other(_))
}

/// Setup names its options in a refusal. Returns words for the page, and the size that would fit.
pub fn setup_refusal(message: &str) -> (String, Option<u32>) {
    const SIZE: &str = "A smaller disk fits: --size-gb ";
    let words = message.replace(
        "Use --keep-outside for game folders, or a larger --size-gb.",
        "Add the games folders on this page, or choose a larger size.",
    );
    let Some((before, after)) = words.split_once(SIZE) else {
        return (words, None);
    };
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, rest) = after.split_at(digits);
    let Ok(size) = number.parse() else {
        return (words, None);
    };
    let rest = rest.trim_start_matches('.');
    let text = format!("{before}A size of {size} GB fits. It is chosen below now.{rest}");
    (text, Some(size))
}

/// `rewind.exe` refuses to freeze the PC while files are half moved. That is a next step and not an
/// error.
pub fn must_restart_first(action: Action, failure: &Failure) -> bool {
    let message = failure.message.to_lowercase();
    action == Action::Freeze && message.contains("restart the pc")
}

/// "0:30", rounded up so that it never shows 0:00 while the wait goes on.
pub fn countdown(left: Duration) -> String {
    let seconds = left.as_millis().div_ceil(1000);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn elapsed(seconds: u64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, s) => format!("{m} min {s:02} s"),
    }
}

/// Only the original Windows needs an administrator, because there is no Rewind service that does
/// the work. In FROZEN and THAWED the owner password is enough. The warning that this PC is not
/// protected must be visible to everyone, so there it is asked for later.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn needs_administrator(status: &StatusResult) -> bool {
    matches!(status, Ok(status) if status.booted == Booted::Original
        && (status.protection != Protection::Problem || is_unfinished(status)))
}

/// Something went wrong, in words for the owner. `detail` is for whoever helps them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub detail: Option<String>,
    /// Nothing was changed, because the owner password is needed and none was given.
    pub asks_password: bool,
}

/// The exit code of `rewind.exe` when it needs the owner password and got none.
pub const ASKS_PASSWORD: i32 = 3;

/// Everything a finished `rewind.exe` left behind.
#[derive(Debug, Clone, Default)]
pub struct Finished {
    pub success: bool,
    /// `None` if the system stopped it.
    pub code: Option<i32>,
    /// Exit code in words, as the system reports it.
    pub exit: String,
    pub stdout: String,
    pub stderr: String,
}

/// `rewind.exe` ended without an answer: it crashed or somebody stopped it.
pub const STOPPED: &str = "Rewind stopped unexpectedly and did not say if it finished.";

pub fn read_status(done: &Finished) -> Result<Status, Failure> {
    read_answer(
        done,
        "Rewind stopped unexpectedly while it checked this PC.",
    )
}

/// For the commands that only look. `stopped` is said if there is no answer at all.
pub fn read_answer<T: DeserializeOwned>(done: &Finished, stopped: &str) -> Result<T, Failure> {
    if done.success
        && let Some(answer) = json(&done.stdout)
    {
        return Ok(answer);
    }
    Err(match json::<Outcome>(&done.stdout) {
        Some(outcome) if !outcome.message.trim().is_empty() => Failure {
            message: outcome.message,
            detail: detail(done),
            ..Default::default()
        },
        _ => Failure {
            message: stopped.into(),
            detail: detail(done),
            ..Default::default()
        },
    })
}

pub fn read_outcome(done: &Finished) -> Result<Outcome, Failure> {
    match json::<Outcome>(&done.stdout) {
        Some(outcome) if outcome.ok && done.success => Ok(outcome),
        Some(outcome) if !outcome.ok && !outcome.message.trim().is_empty() => Err(Failure {
            message: outcome.message,
            detail: detail(done),
            asks_password: done.code == Some(ASKS_PASSWORD),
        }),
        _ => Err(Failure {
            message: STOPPED.into(),
            detail: detail(done),
            ..Default::default()
        }),
    }
}

/// The answer is the last line. Lines before it are progress.
fn json<T: DeserializeOwned>(stdout: &str) -> Option<T> {
    let text = stdout.trim_start_matches('\u{feff}').trim();
    let last = text.lines().next_back()?;
    serde_json::from_str(last)
        .or_else(|_| serde_json::from_str(text))
        .ok()
}

/// The end of the error output, or else of the normal output, and the exit code.
fn detail(done: &Finished) -> Option<String> {
    const MAX_CHARS: usize = 600;
    let text = [&done.stderr, &done.stdout]
        .into_iter()
        .map(|t| t.trim())
        .find(|t| !t.is_empty() && !t.starts_with('{'))
        .unwrap_or_default();
    let skip = text.chars().count().saturating_sub(MAX_CHARS);
    let tail: String = text.chars().skip(skip).collect();
    let exit = if done.success { "" } else { done.exit.as_str() };
    let parts: Vec<&str> = [tail.as_str(), exit]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// A line of output worth showing while a command runs.
pub fn progress_line(raw: &str) -> Option<String> {
    let line = raw
        .trim_start_matches('\u{feff}')
        .trim()
        .rsplit('\r')
        .next()?
        .trim();
    (!line.is_empty() && !line.starts_with('{')).then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Protection::*;
    use rewind_core::status::{DriveMode, Service};
    use rewind_core::{
        engine,
        types::{Layer, Mode, Session},
    };

    const LATER: Duration = Duration::from_secs(3600);
    const ALL: [Protection; 6] = [NotInstalled, Frozen, Thawed, Finishing, Original, Problem];
    const ACTIONS: [Action; 11] = [
        Action::Setup,
        Action::Thaw,
        Action::Freeze,
        Action::Discard,
        Action::RollBack,
        Action::Restart,
        Action::Original,
        Action::Rescue,
        Action::Menu,
        Action::Repair,
        Action::Remove,
    ];

    fn status(protection: Protection) -> Status {
        Status {
            protection,
            problem: None,
            warning: None,
            layer: Some(1),
            layer_count: 2,
            can_roll_back: false,
            booted: Booted::Session(Session::A),
            next_boot: Some(BootTarget::Session(Session::B)),
            windows: "Windows 11 Pro".into(),
            secure_boot: Some(true),
            free_gb: 100,
            password_set: true,
            original_password_set: false,
            start_menu: false,
            drives: vec![],
            folders: vec![],
            old_copies: vec![],
        }
    }

    fn done(success: bool, stdout: &str, stderr: &str) -> Finished {
        Finished {
            success,
            code: Some(i32::from(!success)),
            exit: "exit code: 1".into(),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    /// Word for word what `rewind.exe` printed on a PC where setup had crashed.
    const UNFINISHED: &str = r#"{"protection":"problem","problem":"The setup of Rewind did not finish. Run uninstall, then setup again.","warning":null,"layer":null,"layer_count":0,"can_roll_back":false,"booted":{"kind":"original"},"next_boot":null,"windows":"Windows 10 Pro 22H2 (build 19045)","secure_boot":true,"free_gb":165,"password_set":false,"drives":[],"folders":[],"old_copies":[]}"#;

    #[test]
    fn a_setup_that_did_not_finish_is_its_own_state() {
        let mut s = read_status(&done(true, UNFINISHED, "")).unwrap();
        let now = |s: &Status, uptime| State::now(Some(&Ok(s.clone())), uptime);
        assert_eq!(now(&s, LATER), State::Unfinished);
        assert_eq!(now(&s, Duration::ZERO), State::Unfinished, "no waiting");
        assert!(needs_administrator(&Ok(s.clone())), "to remove it");
        // The same words anywhere else mean something else.
        s.booted = Booted::Session(Session::A);
        assert_eq!(now(&s, LATER), State::Problem);
        s.booted = Booted::Original;
        s.problem = Some("Rewind did not start.".into());
        assert_eq!(now(&s, LATER), State::Unprotected);
    }

    #[test]
    fn only_some_failures_of_setup_leave_something_behind() {
        let failure = |message: &str| Failure {
            message: message.into(),
            detail: None,
            ..Default::default()
        };
        let undo = "Setup failed, and putting everything back failed too (Access is denied). Run \
                    \"uninstall --yes\". Setup failed because: the disk is full";
        assert!(leaves_unfinished(&failure(STOPPED)));
        assert!(leaves_unfinished(&failure(undo)));
        assert!(!leaves_unfinished(&failure(
            "Setup failed and everything was put back: the disk is full"
        )));
        assert!(!leaves_unfinished(&failure("This PC is not ready.")));
    }

    #[test]
    fn only_frozen_says_frozen() {
        for protection in ALL {
            let state = State::now(Some(&Ok(status(protection))), LATER);
            assert_eq!(state.word().contains("FROZEN"), protection == Frozen);
            assert_eq!(state.word().contains("THAWED"), protection == Thawed);
        }
        let failed = Err(Failure {
            message: "x".into(),
            detail: None,
            ..Default::default()
        });
        assert_eq!(State::now(Some(&failed), LATER), State::Unknown);
        assert_eq!(State::now(None, LATER), State::Checking);
    }

    #[test]
    fn a_problem_is_not_shown_while_windows_is_starting() {
        let problem = Ok(status(Problem));
        let after = |seconds| State::now(Some(&problem), Duration::from_secs(seconds));
        assert_eq!(after(5), State::GettingReady);
        assert_eq!(after(119).recheck(), Duration::from_secs(5));
        assert_eq!(after(120), State::Problem);
        let thawed = Ok(status(Thawed));
        assert_eq!(State::now(Some(&thawed), Duration::ZERO), State::Thawed);
    }

    #[test]
    fn frozen_offers_thaw_and_undo_only_when_possible() {
        let mut s = status(Frozen);
        assert_eq!(offered(&s), [Action::Thaw]);
        s.can_roll_back = true;
        assert_eq!(offered(&s), [Action::Thaw, Action::RollBack]);
    }

    #[test]
    fn nothing_is_offered_before_setup_or_while_saving() {
        assert_eq!(offered(&status(NotInstalled)), []);
        assert_eq!(offered(&status(Finishing)), []);
    }

    /// The rules against the real engine, so the two cannot drift apart.
    #[test]
    fn offers_match_the_engine() {
        let see = |mode, booted| {
            let state = rewind_core::types::State {
                mode,
                layers: vec![
                    Layer {
                        id: 0,
                        parent: None,
                    },
                    Layer {
                        id: 1,
                        parent: Some(0),
                    },
                ],
                fresh: Session::B,
                ..rewind_core::types::State::installed()
            };
            engine::status(Some(&state), booted, Service::Done)
        };
        let a = Booted::Session(Session::A);
        use Action::{Discard, Freeze, Repair, Restart, RollBack, Thaw};
        for (mode, booted, actions, updates, next) in [
            (Mode::Frozen(0), a, vec![Thaw], 0, State::Frozen),
            (
                Mode::Maintenance(1),
                Booted::Layer(1),
                vec![Freeze, Discard],
                0,
                State::Thawed,
            ),
            (
                Mode::Maintenance(1),
                a,
                vec![Restart, Discard],
                0,
                State::Thawed,
            ),
            (
                Mode::Maintenance(1),
                Booted::Original,
                vec![Restart, Repair, Discard],
                0,
                State::Thawed,
            ),
            (
                Mode::Frozen(1),
                Booted::Original,
                vec![Restart, Repair, RollBack],
                1,
                State::Frozen,
            ),
            (Mode::Commit(1), a, vec![], 1, State::Frozen),
        ] {
            let status = see(mode, booted);
            assert_eq!(offered(&status), actions, "{mode:?} {booted:?}");
            assert_eq!(saved_updates(&status), updates, "{mode:?} {booted:?}");
            assert_eq!(after_restart(&status).0, next, "{mode:?} {booted:?}");
        }
        let locked_layer_started = see(Mode::Frozen(1), Booted::Layer(1));
        assert_eq!(after_restart(&locked_layer_started).0, State::Original);
    }

    #[test]
    fn repair_and_remove_only_where_they_are_not_refused() {
        for protection in ALL {
            let mut s = status(protection);
            s.can_roll_back = true;
            s.next_boot = Some(BootTarget::Layer(1));
            let shown = [offered(&s), more_actions(&s).to_vec()].concat();
            let original = protection == Original;
            assert_eq!(shown.contains(&Action::Repair), original);
            assert_eq!(shown.contains(&Action::Remove), original);
            assert!(!(original && shown.contains(&Action::Original)));
        }
    }

    #[test]
    fn after_restart_covers_every_target() {
        let mut s = status(Frozen);
        assert!(after_restart(&s).1.contains("wiped"));
        s.next_boot = None;
        assert_eq!(after_restart(&s).0, State::Unknown);
        s = status(NotInstalled);
        assert_eq!(after_restart(&s), (State::NotSetUp, "Nothing is wiped."));
        s = status(Problem);
        s.next_boot = Some(BootTarget::Original);
        assert_eq!(after_restart(&s).0, State::Original);
    }

    #[test]
    fn the_strip_shows_the_state_after_the_action() {
        let s = status(Frozen);
        assert_eq!(Action::Thaw.after(&s).0, State::Thawed);
        assert_eq!(Action::Original.after(&s).0, State::Original);
        assert_eq!(Action::Restart.after(&s), after_restart(&s));
        for action in [
            Action::Setup,
            Action::Freeze,
            Action::Discard,
            Action::RollBack,
            Action::Repair,
        ] {
            assert_eq!(action.after(&s).0, State::Frozen, "{action:?}");
        }
        let mut thawed = status(Original);
        thawed.next_boot = Some(BootTarget::Layer(1));
        assert_eq!(Action::Repair.after(&thawed).0, State::Thawed);
        assert_eq!(Action::Discard.after(&thawed).0, State::Frozen);
    }

    #[test]
    fn confirmations_name_every_loss() {
        for action in ACTIONS {
            let lost = action.confirmation(&status(Frozen), "").unwrap().lost;
            let restarts = matches!(
                action,
                Action::Thaw | Action::Original | Action::Rescue | Action::Menu
            );
            let loses = action.cannot_undo() || restarts;
            assert_eq!(lost.is_some(), loses, "{action:?}");
            assert_eq!(
                lost.is_some_and(|text| text.contains("cannot undo")),
                action.cannot_undo(),
                "{action:?}"
            );
        }
        assert_eq!(
            Action::Original
                .confirmation(&status(Thawed), "")
                .unwrap()
                .lost,
            None
        );
    }

    #[test]
    fn no_padlock_words_on_screen() {
        for action in ACTIONS {
            let ask = action.confirmation(&status(Frozen), "").unwrap();
            for text in [
                action.label(),
                action.description(Frozen),
                &ask.title,
                &ask.then,
                ask.confirm,
            ] {
                let text = text.to_lowercase();
                assert!(
                    !text.contains("lock") && !text.contains("protect"),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn commands_match_the_contract() {
        let args = |action: Action| action.args(&SetupChoices::default()).unwrap();
        for (action, command) in [
            (Action::Thaw, "thaw"),
            (Action::Freeze, "freeze"),
            (Action::Discard, "discard"),
            (Action::RollBack, "rollback"),
            (Action::Original, "original"),
            (Action::Repair, "repair"),
        ] {
            assert_eq!(args(action), [command, "--password-stdin", "--json"]);
        }
        assert_eq!(
            args(Action::Remove),
            ["uninstall", "--yes", "--password-stdin", "--json"]
        );
        assert_eq!(
            args(Action::Setup),
            ["setup", "--yes", "--password-stdin", "--json"]
        );
        assert_eq!(args(Action::Rescue), ["original", "--json"]);
        assert_eq!(args(Action::Menu), ["menu", "--json"]);
        assert_eq!(Action::Restart.args(&SetupChoices::default()), None);
        let chosen = SetupChoices {
            size_gb: Some(150),
            keep_outside: vec![r"C:\Games".into()],
            freeze_drives: vec!['E'],
            freeze_folders: vec![r"D:\My School".into()],
            added: String::new(),
            check_account: None,
        };
        let setup = Action::Setup.args(&chosen).unwrap().join("|");
        assert_eq!(
            setup,
            r"setup|--size-gb|150|--keep-outside|C:\Games|--freeze-drive|E|--freeze-folder|D:\My School|--yes|--password-stdin|--json"
        );
        for (job, name) in [
            (PasswordJob::Check, "check"),
            (PasswordJob::Change, "change"),
            (PasswordJob::Reset, "reset"),
        ] {
            assert_eq!(job.args(), ["password", name, "--password-stdin", "--json"]);
        }
    }

    #[test]
    fn a_new_password_is_long_enough_and_typed_twice() {
        use NewPasswordProblem::*;
        assert_eq!(check_new_password("", ""), Err(TooShort));
        assert_eq!(check_new_password("ééééé", "ééééé"), Err(TooShort));
        assert_eq!(check_new_password("123456", "123457"), Err(NotTheSame));
        assert_eq!(check_new_password("123456", "123456"), Ok(()));
    }

    #[test]
    fn only_the_original_windows_asks_for_an_administrator() {
        for protection in ALL {
            let mut s = status(protection);
            if matches!(protection, NotInstalled | Original) {
                s.booted = Booted::Original;
            } else {
                s.booted = Booted::Session(Session::A);
            }
            let original = matches!(protection, NotInstalled | Original);
            assert_eq!(needs_administrator(&Ok(s)), original, "{protection:?}");
        }
        let failed = Failure {
            message: "x".into(),
            detail: None,
            ..Default::default()
        };
        assert!(!needs_administrator(&Err(failed)));
    }

    #[test]
    fn everything_but_first_setup_needs_the_password() {
        for protection in ALL {
            assert_eq!(
                needs_password(&status(protection)),
                protection != NotInstalled
            );
        }
    }

    #[test]
    fn reads_why_a_password_was_refused() {
        let read = |message: &str| {
            refused(Failure {
                message: message.into(),
                detail: None,
                ..Default::default()
            })
        };
        let wait = |seconds| Refused::Wait(Duration::from_secs(seconds));
        assert_eq!(read("Wrong password."), Refused::Wrong);
        assert_eq!(
            read("Wrong password. Wait 30 seconds, then try again."),
            wait(30)
        );
        assert_eq!(
            read("Too many wrong passwords. Wait 1 seconds, then try again."),
            wait(1)
        );
        assert_eq!(
            read("Too many wrong passwords. Wait 900 seconds, then try again."),
            wait(900)
        );
        for other in [
            "",
            "Please wait",
            "wait -3 seconds",
            "The saved password is damaged: x",
        ] {
            assert!(matches!(read(other), Refused::Other(_)), "{other}");
        }
    }

    #[test]
    fn countdown_never_reaches_zero_early() {
        assert_eq!(countdown(Duration::from_secs(30)), "0:30");
        assert_eq!(countdown(Duration::from_millis(1)), "0:01");
        assert_eq!(countdown(Duration::from_secs(900)), "15:00");
    }

    #[test]
    fn saved_updates_leave_out_the_first_copy_and_unsaved_changes() {
        let mut s = status(Protection::Frozen);
        s.layer_count = 3;
        assert_eq!(saved_updates(&s), 2);
        s.next_boot = Some(BootTarget::Layer(2));
        assert_eq!(saved_updates(&s), 1);
        s.layer_count = 0;
        assert_eq!(saved_updates(&s), 0);
    }

    #[test]
    fn reads_a_status_with_noise_around_it() {
        let expected = status(Protection::Frozen);
        let line = serde_json::to_string(&expected).unwrap();
        let pretty = serde_json::to_string_pretty(&expected).unwrap();
        for text in [
            line.clone(),
            format!("\u{feff}{line}\r\n"),
            format!("warning: slow disk\r\n{line}\r\n\r\n"),
            pretty,
        ] {
            assert_eq!(
                read_status(&done(true, &text, "")),
                Ok(expected.clone()),
                "{text}"
            );
        }
    }

    #[test]
    fn a_status_from_a_failed_command_is_not_trusted() {
        let line = serde_json::to_string(&status(Protection::Frozen)).unwrap();
        assert!(read_status(&done(false, &line, "")).is_err());
    }

    #[test]
    fn garbage_is_a_failure_never_a_success() {
        for text in [
            "",
            "   \r\n",
            "Access is denied.",
            "{",
            "null",
            "[]",
            "{}",
            r#"{"ok":true}"#,
            r#"{"ok":"yes","message":"x","will_restart":false}"#,
            "{\"ok\":true,\"message\":\"done\",\"will_restart\":false}\ntrailing words",
            "\u{fffd}\u{0}\u{fffd}",
        ] {
            for success in [true, false] {
                let outcome = read_outcome(&done(success, text, "")).unwrap_err();
                assert!(!outcome.message.is_empty());
                assert!(read_status(&done(success, text, "")).is_err(), "{text:?}");
            }
        }
    }

    #[test]
    fn reads_an_outcome_after_progress_lines() {
        let text = "Copying Windows\r\n50 %\r\n{\"ok\":true,\"message\":\"Done.\",\"will_restart\":true}\r\n";
        let outcome = read_outcome(&done(true, text, "")).unwrap();
        assert_eq!(
            (outcome.message.as_str(), outcome.will_restart),
            ("Done.", true)
        );
    }

    #[test]
    fn success_needs_both_the_answer_and_the_exit_code() {
        let ok = r#"{"ok":true,"message":"Done.","will_restart":true}"#;
        assert!(read_outcome(&done(false, ok, "")).is_err());
        let failed = r#"{"ok":false,"message":"Not enough space.","will_restart":false}"#;
        for success in [true, false] {
            let failure = read_outcome(&done(success, failed, "")).unwrap_err();
            assert_eq!(failure.message, "Not enough space.");
        }
    }

    #[test]
    fn failure_details_keep_the_end_of_the_error_output() {
        let long = format!("{}THE END", "é".repeat(5000));
        let detail = read_outcome(&done(false, "", &long))
            .unwrap_err()
            .detail
            .unwrap();
        assert!(detail.contains("THE END") && detail.contains("exit code: 1"));
        assert!(detail.chars().count() < 700);
    }

    #[test]
    fn progress_shows_words_not_json() {
        assert_eq!(progress_line("Copying\r\n").as_deref(), Some("Copying"));
        assert_eq!(progress_line("10 %\r20 %\r\n").as_deref(), Some("20 %"));
        assert_eq!(progress_line("\r\n"), None);
        assert_eq!(progress_line("{\"ok\":true}"), None);
    }

    #[test]
    fn elapsed_time_reads_naturally() {
        assert_eq!(elapsed(5), "5 s");
        assert_eq!(elapsed(125), "2 min 05 s");
    }

    #[test]
    fn undo_mentions_frozen_drives_only_if_there_are_any() {
        let mut status = status(Frozen);
        let lost = |status: &Status| {
            let ask = Action::RollBack.confirmation(status, "").unwrap();
            ask.lost.unwrap().contains("drives and folders")
        };
        assert!(!lost(&status));
        status.folders = vec![rewind_core::status::Folder {
            id: 1,
            path: r"D:\School".into(),
            size_gb: None,
            mode: DriveMode::Frozen,
            next_mode: DriveMode::Frozen,
            prepared: true,
            follows_drive: false,
            cannot_change: None,
            note: None,
            old_files_gb: None,
        }];
        assert!(lost(&status));
    }

    #[test]
    fn a_refused_freeze_can_mean_restart_first() {
        let failure = |message: &str| Failure {
            message: message.into(),
            detail: None,
            ..Default::default()
        };
        let first = failure("Restart the PC to finish thawing first.");
        assert!(must_restart_first(Action::Freeze, &first));
        let moving = failure(
            r#"C:\Games is still being moved. Wait until its files are copied and restart the PC. Then choose "Freeze PC" again."#,
        );
        assert!(must_restart_first(Action::Freeze, &moving));
        assert!(!must_restart_first(Action::Thaw, &first));
        let full = failure("There is not enough free space.");
        assert!(!must_restart_first(Action::Freeze, &full));
    }

    #[test]
    fn an_unwanted_original_windows_is_a_warning_at_once() {
        let mut wanted = status(Original);
        wanted.booted = Booted::Original;
        let mut unwanted = wanted.clone();
        unwanted.protection = Problem;
        for uptime in [Duration::ZERO, LATER] {
            let now = |status: &Status| State::now(Some(&Ok(status.clone())), uptime);
            assert_eq!(now(&wanted), State::Original);
            assert_eq!(now(&unwanted), State::Unprotected);
        }
        assert_eq!(offered(&unwanted)[..2], [Action::Restart, Action::Repair]);
        assert_eq!(offered(&unwanted), offered(&wanted));
        // Otherwise "No" to the question of Windows would hide the warning.
        assert!(needs_administrator(&Ok(wanted)));
        assert!(!needs_administrator(&Ok(unwanted)));
    }

    #[test]
    fn a_full_disk_does_not_push_a_restart() {
        let mut full = status(Problem);
        full.problem = Some("The disk is too full. After a restart Windows may not start.".into());
        full.can_roll_back = true;
        assert_eq!(offered(&full), [Action::RollBack, Action::Restart]);
        let then = |status: &Status| Action::Restart.confirmation(status, "").unwrap().then;
        assert!(then(&full).contains("may not start"));
        assert!(!then(&status(Problem)).contains("may not start"));
        assert_eq!(offered(&status(Problem))[0], Action::Restart);
    }

    /// The words from a real PC whose disk had filled up while it was THAWED.
    const FELL_BACK: &str = "Rewind did not start, so this PC runs the original Windows and is not \
                             protected. Do not let customers use it. Restart the PC. If this comes \
                             back, repair Rewind.";
    const FULL: &str = "The disk is too full. After a restart Windows may not start. Make room \
                        before you restart this PC. 90 GB of free space is needed on the real \
                        disk, and there are 0 GB.";

    fn fell_back(problem: String) -> Status {
        let mut s = status(Problem);
        s.booted = Booted::Original;
        s.next_boot = Some(BootTarget::Layer(3));
        s.problem = Some(problem);
        s
    }

    #[test]
    fn in_the_original_windows_a_full_disk_comes_before_a_restart() {
        let full = fell_back(format!("{FELL_BACK} {FULL}"));
        assert!(is_too_full(&full) && !is_damaged(&full));
        assert_eq!(urgent(&full), Some(FULL), "without the advice to restart");
        assert_eq!(offered(&full), [Action::Discard]);
        assert_eq!(after_restart(&full).0, State::Unknown);
        // The same for somebody who wanted to be there.
        let mut wanted = full.clone();
        wanted.protection = Original;
        (wanted.problem, wanted.warning) = (None, Some(FULL.into()));
        assert_eq!(urgent(&wanted), Some(FULL));
        assert_eq!(offered(&wanted), [Action::Discard]);
        // As soon as there is room, the restart comes first again.
        let room = fell_back(FELL_BACK.into());
        assert_eq!(urgent(&room), None);
        assert_eq!(offered(&room)[0], Action::Restart);
        assert_eq!(after_restart(&room).0, State::Thawed);
    }

    #[test]
    fn damaged_changes_come_before_the_full_disk() {
        for more in ["", FULL] {
            let damaged = fell_back(format!("{FELL_BACK} {DAMAGED} Delete them. {more}"));
            assert!(is_damaged(&damaged));
            assert!(urgent(&damaged).unwrap().starts_with(DAMAGED));
            assert_eq!(offered(&damaged), [Action::Discard]);
            assert_eq!(after_restart(&damaged).0, State::Unknown);
            let ask = Action::Discard.confirmation(&damaged, "").unwrap();
            assert!(ask.lost.unwrap().contains("since you thawed this PC"));
            assert!(!ask.then.contains("Make room first"));
        }
    }

    #[test]
    fn a_restart_that_may_not_be_clean_waits_for_room() {
        let mut s = status(Problem);
        s.can_roll_back = true;
        s.problem = Some(NOT_CLEAN_WORDS.into());
        assert!(needs_room(&s) && !is_too_full(&s));
        assert_eq!(urgent(&s), Some(NOT_CLEAN_WORDS));
        assert_eq!(offered(&s), [Action::Restart]);
        assert_eq!(
            Action::Restart.description_for(&s),
            "Only after you have made room."
        );
        assert_eq!(after_restart(&s).0, State::Unknown);
        let ask = Action::Restart.confirmation(&s, "").unwrap();
        assert!(ask.then.starts_with("The restart may not be clean."));
    }

    const NOT_CLEAN_WORDS: &str = "The next restart may not be clean. The changes could not be \
                                   locked in, and there is no room to go back to them. 53 GB of \
                                   free space is needed on the real disk, and there are 9 GB. \
                                   Then restart this PC.";

    #[test]
    fn without_room_for_the_changes_a_restart_is_no_help() {
        let mut s = status(Problem);
        s.booted = Booted::Layer(3);
        s.next_boot = Some(BootTarget::Layer(3));
        let start = "The space for the thawed changes is not reserved.";
        s.problem = Some(format!(
            "{start} Restart the PC before you change anything."
        ));
        assert_eq!(offered(&s)[0], Action::Restart);
        assert_eq!(urgent(&s), None);
        let words = format!(
            "{start} There is no room for it on the real disk. Delete the changes, make room, and \
             thaw again."
        );
        s.problem = Some(words.clone());
        assert_eq!(offered(&s), [Action::Discard, Action::Freeze]);
        assert_eq!(urgent(&s), Some(&*words));
    }

    /// The last words of the service while Windows runs.
    #[test]
    fn a_disk_that_a_restart_does_not_empty_is_too_full() {
        let mut s = status(Problem);
        s.problem = Some(
            "The disk is too full. A restart does not help. Delete or move at least 9 GB of files \
             from it, such as games in a folder that is never wiped."
                .into(),
        );
        assert!(is_too_full(&s));
        assert_eq!(offered(&s).last(), Some(&Action::Restart));
    }

    /// The words come from the real engine, so the two cannot drift apart.
    #[test]
    fn a_freeze_that_failed_after_the_restart_is_not_called_finished() {
        let state = rewind_core::types::State {
            mode: Mode::Maintenance(1),
            layers: vec![
                Layer {
                    id: 0,
                    parent: None,
                },
                Layer {
                    id: 1,
                    parent: Some(0),
                },
            ],
            fresh: Session::B,
            not_locked: Some("The disk is full.".into()),
            ..rewind_core::types::State::installed()
        };
        let mut s = engine::status(Some(&state), Booted::Layer(1), Service::Done);
        assert_eq!(heading(&s), "Your changes are not frozen yet.");
        assert_eq!(offered(&s), [Action::Freeze, Action::Discard]);
        s.warning = None;
        assert!(heading(&s).starts_with("Finished installing"));
    }

    #[test]
    fn a_restart_finishes_as_soon_as_there_is_room() {
        for text in [
            "There is enough room now. Restart this PC to finish locking in the changes.",
            "The next restart may not be clean. Restart the PC.",
        ] {
            let mut s = status(Problem);
            s.problem = Some(text.into());
            assert!(!needs_room(&s), "{text}");
            assert_eq!(offered(&s)[0], Action::Restart);
        }
    }

    #[test]
    fn the_name_of_the_account_is_an_argument_and_the_password_is_not() {
        let choices = SetupChoices {
            check_account: Some("-Owner of PC".into()),
            ..Default::default()
        };
        let args = Action::Setup.args(&choices).unwrap();
        assert!(args.contains(&"--check-account=-Owner of PC".to_owned()));
        let args = Action::Remove.args(&choices).unwrap();
        assert!(!args.iter().any(|arg| arg.contains("Owner")));
    }

    #[test]
    fn a_slow_service_is_no_problem_for_five_minutes() {
        let mut s = status(Problem);
        let now =
            |s: &Status, seconds| State::now(Some(&Ok(s.clone())), Duration::from_secs(seconds));
        assert_eq!(now(&s, 119), State::GettingReady);
        assert_eq!(now(&s, 120), State::Problem);
        // The words come from the real engine, so the two cannot drift apart.
        let state = rewind_core::types::State {
            fresh: Session::B,
            ..rewind_core::types::State::installed()
        };
        let session = Booted::Session(Session::A);
        s = engine::status(Some(&state), session, Service::Working);
        assert_eq!(s.protection, Problem);
        assert_eq!(now(&s, 299), State::GettingReady);
        assert_eq!(now(&s, 300), State::Problem);
        // The owner must act at once, whatever else is wrong.
        let not_ready = s.problem.clone().unwrap();
        for problem in [
            FULL.to_owned(),
            format!("{FULL} {not_ready}"),
            format!("{not_ready} {FULL}"),
            format!("Something else. {FULL}"),
        ] {
            s.problem = Some(problem);
            assert_eq!(now(&s, 0), State::Problem, "{:?}", s.problem);
        }
        // Space that is only low comes as a warning, and that can wait.
        s.problem = Some(not_ready);
        s.warning = Some("The disk is getting full.".into());
        assert_eq!(now(&s, 0), State::GettingReady);
    }

    #[test]
    fn a_restart_that_never_came_gives_the_buttons_back() {
        let mut s = status(Problem);
        s.problem = Some(
            "This PC should have restarted by itself by now. Restart the PC. Rewind then goes on \
             where it stopped."
                .into(),
        );
        assert_eq!(offered(&s)[0], Action::Restart);
        assert_eq!(urgent(&s), None);
    }

    /// The words are those of `check_menu` and `restart_into_menu` in `rewind.exe`.
    #[test]
    fn the_reasons_for_no_menu_are_plain_words() {
        for (message, wanted) in [
            (
                "This PC is saving changes. Wait until it is frozen, then try again.",
                "you see FROZEN",
            ),
            (
                "Something else is waiting for the next start, such as an update of Windows. \
                 Restart this PC first, then try again.",
                "from the Start menu",
            ),
            (
                "Everybody could use the original Windows, so the menu is not shown. These \
                 accounts have no password: Shop.",
                "Shop. Only somebody who knows the owner password can change that. For an emergency",
            ),
            (
                "Setup did not finish closing the original Windows for customers, so the menu is \
                 not shown.",
                "Only somebody who knows",
            ),
            (
                "Windows has just started. Try again in 41 seconds.",
                "in 41 seconds",
            ),
            (
                "The next start is not ready yet. Try again in a minute.",
                "in a minute",
            ),
        ] {
            let words = menu_refusal(message);
            assert!(words.contains(wanted), "{words}");
            assert!(
                !words.contains("Everybody") && !words.contains("  "),
                "{words}"
            );
        }
    }

    #[test]
    fn a_refused_setup_names_the_size_that_fits() {
        let text = "124 GB of free space is needed for a 64 GB disk. There are 117 GB. A smaller \
                    disk fits: --size-gb 57.";
        let (words, size) = setup_refusal(text);
        assert_eq!(size, Some(57));
        assert!(words.ends_with("There are 117 GB. A size of 57 GB fits. It is chosen below now."));
        let (words, size) = setup_refusal(
            "Too many for a 64 GB disk. Use --keep-outside for game folders, or a larger --size-gb.",
        );
        assert!(size.is_none() && !words.contains("--"), "{words}");
        assert_eq!(setup_refusal("Other."), ("Other.".into(), None));
    }
}
