use crate::status::DriveMode;
use serde::{Deserialize, Serialize};

/// Number of a layer: `disks\layer-<id>.vhdx`, with its empty child in `disks\template-<id>.vhdx`.
pub type LayerId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Session {
    A,
    B,
}

impl Session {
    pub fn other(self) -> Self {
        match self {
            Session::A => Session::B,
            Session::B => Session::A,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "layer", rename_all = "snake_case")]
pub enum Mode {
    /// Customers use throwaway sessions on top of this layer.
    Frozen(LayerId),
    /// The owner is changing this new layer. Changes are kept.
    Maintenance(LayerId),
    /// This layer is finished and gets locked in from the next session boot.
    Commit(LayerId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    /// `None` for layer 0.
    pub parent: Option<LayerId>,
}

/// Saved as `state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub mode: Mode,
    /// The layer the session disks are built on right now.
    pub session_layer: LayerId,
    pub layers: Vec<Layer>,
    /// The session prepared for the next boot.
    pub fresh: Session,
    /// Why the last freeze failed. The thawed layer goes on until the next freeze or discard.
    #[serde(default)]
    pub not_locked: Option<String>,
    /// Automatic reboots in a row caused by starting an already used session.
    pub used_boots: u8,
    /// How often the layer that is being locked in was started only to be closed. A version without
    /// this field drops it.
    #[serde(default)]
    pub close_tries: u8,
    /// Drives and folders whose files are in Rewind, or on their way in or out.
    #[serde(default)]
    pub places: Vec<Place>,
    /// Never given out twice, so that an old window cannot change the wrong folder.
    #[serde(default)]
    pub next_place: PlaceId,
}

pub type PlaceId = u32;

/// Number of a virtual disk of one place. 0 holds the files that were moved in.
pub type DiskId = u32;

/// A drive or folder with a setting of its own: frozen in virtual disks, or a folder on C: that is
/// always thawed because it is only a link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub id: PlaceId,
    pub target: Target,
    /// How the platform finds the real volume when it has no letter. Only the platform reads it.
    pub volume: String,
    pub stage: Stage,
    pub mode: DriveMode,
    /// The mode from the next start on.
    pub next_mode: DriveMode,
    pub disks: Vec<PlaceDisk>,
    /// Shown for every layer without a disk of its own. Rollback never goes beneath it.
    pub floor: DiskId,
    /// Measured when it was added.
    pub size_bytes: u64,
    /// Size of the originals, measured when they were copied. 0 when they were deleted.
    pub old_bytes: u64,
    /// Why the last [`Work`] on it stopped. It is not tried again until the owner asks.
    pub failed: Option<String>,
    /// Only for a folder on C:, which has no disks.
    #[serde(default)]
    pub link: Option<Link>,
}

/// Which Windows layers have a link in place of the folder. Always names at least the layers that
/// really have it, because the link itself cannot change at the same moment as the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// The first layer with the link. `None` when that layer is gone.
    pub from: Option<LayerId>,
    /// The first layer after it with an ordinary folder again.
    pub until: Option<LayerId>,
    /// Chosen in setup, so the files are in the folder of the original Windows. Rewind must never
    /// delete or move them.
    pub setup: bool,
}

/// Can take hours. Runs apart from the engine, so that nothing waits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// `Platform::copy_in`
    CopyIn,
    /// `Platform::copy_out`
    CopyOut(DiskId),
    /// `Platform::delete_originals`. For a folder on C:, deletes an old copy.
    DeleteOriginals,
}

/// Where the files of a place are seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// `D` for `D:`.
    Drive(char),
    /// A full path such as `D:\Docs`.
    Folder(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceDisk {
    pub id: DiskId,
    /// `None` for disk 0.
    pub parent: Option<DiskId>,
    /// The Windows layer that was thawed when these changes were made.
    pub layer: Option<LayerId>,
}

/// Where the files of a place really are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The originals are in use, and are being copied into disk 0.
    Copying,
    /// The originals are in use. The next start switches to disk 0.
    Copied,
    /// The disks count from here on. The originals are complete, but old. For a folder on C:, the
    /// link may be there or not.
    Moved,
    /// As `Moved`, and shown from its disk once.
    Working,
    /// As `Moved`, and shown from its disk again after a restart. The originals may be deleted.
    Proven,
    /// The owner confirmed that the originals are deleted.
    Cleaning,
    Cleaned,
    /// The disks still count, and are being copied back.
    CopyingOut,
    /// The disks still count. The next start copies what changed, and switches back.
    CopiedOut,
    /// Not in Rewind any more. A drive stays listed like this, because some layers remember that
    /// it has no letter.
    Returned,
}

/// What the platform knows about a drive. All sizes are those of the real volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveFacts {
    pub letter: char,
    pub label: String,
    /// Becomes [`Place::volume`].
    pub volume: String,
    pub size_bytes: u64,
    pub free_bytes: u64,
    /// Used by `Rewind\drive` on it.
    pub rewind_bytes: u64,
    /// Not USB, network or CD.
    pub fixed: bool,
    pub ntfs: bool,
    pub bitlocker: bool,
    /// Holds Windows, or the Rewind folder of this PC.
    pub system: bool,
    /// Any other reason against freezing it, in words for the owner, such as a page file.
    pub other_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderFacts {
    /// The path as it is on the disk, with long names.
    pub path: String,
    /// Becomes [`Place::volume`].
    pub volume: String,
    pub size_bytes: u64,
    pub free_bytes: u64,
    /// Any other reason against freezing it, in words for the owner, such as a link in the path.
    pub other_reason: Option<String>,
}

/// Cheap to read, because every `status` asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceFacts {
    /// The real volume is there. For a folder on C:, see the end of `platform.rs`.
    pub found: bool,
    /// The letter or folder shows a disk of Rewind right now, and nobody replaced the folder.
    pub attached: bool,
    /// Free on the real volume.
    pub free_bytes: u64,
}

/// What Windows was started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Booted {
    Session(Session),
    Layer(LayerId),
    /// The untouched Windows on the real disk.
    Original,
}

/// What the boot menu starts by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum BootTarget {
    Session(Session),
    Layer(LayerId),
    Original,
}
