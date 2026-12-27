use crate::types::{BootTarget, Booted, LayerId, PlaceId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    NotInstalled,
    /// Running a throwaway session. The next restart is clean.
    Frozen,
    /// Changes are being kept.
    Thawed,
    /// An update is being locked in. The PC restarts by itself.
    Finishing,
    /// Running the original Windows, outside Rewind.
    Original,
    /// Something needs the owner. See `problem`.
    Problem,
}

/// Printed by `rewind.exe status --json` and shown by the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub protection: Protection,
    pub problem: Option<String>,
    /// Something the owner should do soon, in words for the owner. The PC is still protected.
    #[serde(default)]
    pub warning: Option<String>,
    pub layer: Option<LayerId>,
    pub layer_count: u32,
    pub can_roll_back: bool,
    pub booted: Booted,
    pub next_boot: Option<BootTarget>,
    pub windows: String,
    pub secure_boot: Option<bool>,
    pub free_gb: u64,
    /// Whether an owner password exists. Readable without the password.
    #[serde(default)]
    pub password_set: bool,
    /// Whether setup gave accounts of the original Windows the password that the owner chose for it.
    /// `uninstall` needs that password to take it away again.
    #[serde(default)]
    pub original_password_set: bool,
    /// Whether this PC has a start menu with the original Windows in it. That Windows then has a
    /// password of its own, and `original` always asks for the owner password.
    #[serde(default)]
    pub start_menu: bool,
    /// Fixed drives other than the Windows drive.
    #[serde(default)]
    pub drives: Vec<Drive>,
    /// Folders with a setting of their own.
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Files of Always THAWED folders on C: that no visible folder uses any more.
    #[serde(default)]
    pub old_copies: Vec<OldCopy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveMode {
    /// Wiped back at every restart while the PC is frozen.
    Frozen,
    /// Changes are always kept, also while the PC is frozen.
    AlwaysThawed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    /// `D` for `D:`.
    pub letter: char,
    pub label: String,
    pub size_gb: u64,
    pub free_gb: u64,
    pub mode: DriveMode,
    /// The mode from the next restart on.
    pub next_mode: DriveMode,
    /// Whether its files were already moved into Rewind, so that a change is quick.
    pub prepared: bool,
    /// Why this drive cannot be frozen, in words for the owner.
    pub cannot_freeze: Option<String>,
    /// What is going on with it, or what to do next, in words for the owner.
    #[serde(default)]
    pub note: Option<String>,
    /// Held by old files that `drives clean` would delete now. `None` if there are none, or if it
    /// is too early to delete them.
    #[serde(default)]
    pub old_files_gb: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// For `folders set`, `remove` and `clean`.
    pub id: PlaceId,
    pub path: String,
    /// Measured when it was added. `None` if it never was.
    pub size_gb: Option<u64>,
    pub mode: DriveMode,
    /// The mode from the next restart on.
    pub next_mode: DriveMode,
    /// Whether its files were already moved into Rewind, so that a change is quick.
    pub prepared: bool,
    /// Its setting is the same as that of its drive, so it makes no difference now.
    #[serde(default)]
    pub follows_drive: bool,
    /// Why it cannot be changed, in words for the owner.
    pub cannot_change: Option<String>,
    /// What is going on with it, or what to do next, in words for the owner.
    #[serde(default)]
    pub note: Option<String>,
    /// Held by old files that `folders clean` would delete now. `None` if there are none, or if
    /// it is too early to delete them.
    #[serde(default)]
    pub old_files_gb: Option<u64>,
}

/// Last line printed on stdout by every command run with `--json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    pub message: String,
    pub will_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldCopy {
    /// For `folders delete-copy`.
    pub id: PlaceId,
    /// The folder it belonged to.
    pub path: String,
    pub size_gb: Option<u64>,
    /// An older layer still uses it, so it cannot be deleted.
    pub needed: bool,
}

/// How far the Rewind service is in this start of Windows. Only it knows whether the next session is
/// clean, because a session that was started keeps its used mark inside itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// `engine::on_boot` has not succeeded yet.
    Working,
    /// It has, and the PC is about to restart.
    Restarting,
    Done,
}
