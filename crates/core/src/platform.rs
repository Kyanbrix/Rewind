use crate::types::{
    BootTarget, Booted, DiskId, DriveFacts, FolderFacts, LayerId, Place, PlaceFacts, Session, State,
};
use anyhow::{Result, bail};
use std::fmt;

/// From [`Platform::create_template`]: trying again would not help. The first sentence is the reason,
/// and more sentences can say what the owner can do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CannotLock(pub String);

impl fmt::Display for CannotLock {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CannotLock {}

/// From `engine::on_boot` and `engine::repair`: a freeze failed, and so did the way back to the
/// thawed layer. The next start tries again. The two parts are for a caller that writes its own `problem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoWayBack {
    /// The error on the way back, and with it what the owner has to do now.
    pub problem: String,
    /// "Why the freeze failed: " and one sentence.
    pub why: String,
}

impl fmt::Display for NoWayBack {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {}", self.problem, self.why)
    }
}

impl std::error::Error for NoWayBack {}

/// The operations Rewind needs from Windows. Each one either finishes completely and is
/// flushed to disk, or leaves the old result in place, so power can be lost between any two.
pub trait Platform {
    fn booted(&self) -> Result<Booted>;
    fn load_state(&self) -> Result<State>;
    fn save_state(&mut self, state: &State) -> Result<()>;

    /// The mark lives inside the running session, so it disappears when the session is refreshed.
    fn session_used(&self) -> Result<bool>;
    fn mark_session_used(&mut self) -> Result<()>;

    /// Replaces a session disk with a copy of the layer's template. Never the running session.
    fn refresh_session(&mut self, session: Session, layer: LayerId) -> Result<()>;
    /// Creates `disks\template-<layer>.vhdx`, an empty child. The layer must not be in use.
    /// If the layer cannot be locked in, fails with [`CannotLock`] and leaves everything as it was,
    /// also an older template: `repair` calls this for layers that are in use.
    fn create_template(&mut self, layer: LayerId) -> Result<()>;
    /// Whether Windows closed this layer the last time it ran. If not, it still has its full size.
    /// Also true if the layer has a template, because then it must not start again. An error counts
    /// as true. Changes nothing.
    fn closed_cleanly(&self, _layer: LayerId) -> Result<bool> {
        Ok(true)
    }
    /// Deletes everything made from the layer by `create_template` and takes away its write
    /// protection, so that it can be started again. Only called while no session is built on it.
    /// The files must be gone from the disk before this returns, also if there were none.
    /// An error is shown to the owner as it is, so it says what to do, in full sentences.
    fn unlock_layer(&mut self, _layer: LayerId) -> Result<()> {
        bail!("This build cannot go back to a thawed layer")
    }
    /// Creates `disks\layer-<layer>.vhdx` as a copy of the parent's template and points the
    /// maintenance boot entry at it.
    fn create_layer(&mut self, layer: LayerId, parent: LayerId) -> Result<()>;
    /// Deletes a layer and its template. Succeeds if they are already gone.
    fn delete_layer(&mut self, layer: LayerId) -> Result<()>;

    /// Fails if the disk of the target is missing. Is also called for the default that is set
    /// already, and for the running session.
    fn set_default(&mut self, target: BootTarget) -> Result<()>;
    fn reboot(&mut self) -> Result<()>;

    // Places: drives other than C:, and single folders. For a folder on C: (`Place::link`), see the
    // end. Their disks are on the real volume, see
    // `store::PlacePaths`, where customers must not be able to change them. No disk of a place is
    // open when Windows starts. A place that is missing, full or damaged is an error here.
    // Nothing done to a letter or a mount may be taken as still done after a restart.

    fn drive_facts(&self, _letter: char) -> Result<DriveFacts> {
        bail!(NO_PLACES)
    }
    /// Opens the path without following links, and measures the folder.
    fn folder_facts(&self, _path: &str) -> Result<FolderFacts> {
        bail!(NO_PLACES)
    }
    fn place_facts(&self, _place: &Place) -> Result<PlaceFacts> {
        bail!(NO_PLACES)
    }

    /// First puts the originals out of sight, as `hide_originals`. Then shows the disk at the
    /// letter or folder, and changes are kept in it.
    fn attach(&mut self, _place: &Place, _disk: DiskId) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// As `attach`, but shows a new empty child of the disk, made over the one of the last start.
    fn attach_throwaway(&mut self, _place: &Place, _disk: DiskId) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// Takes the letter from the real volume, or moves the original folder aside on its volume
    /// and leaves an empty one. Does nothing to an attached disk.
    fn hide_originals(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }

    /// Creates an empty child of a closed disk, over an older file.
    fn create_place_disk(&mut self, _place: &Place, _disk: DiskId, _parent: DiskId) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// Succeeds if it is already gone.
    fn delete_place_disk(&mut self, _place: &Place, _disk: DiskId) -> Result<()> {
        bail!(NO_PLACES)
    }

    // `copy_in`, `copy_out` and `delete_originals` run outside the engine, see `engine::next_work`.
    // They and the functions after them can be cut in the middle. Calling one again finishes it.

    /// Copies the originals into disk 0 while they may be in use, and compares the contents.
    /// Leaves out the `Rewind` folder, and copies a mounted folder as an empty one. Never changes
    /// an original. Lists what it copied. Returns the size of the originals.
    fn copy_in(&mut self, _place: &Place) -> Result<u64> {
        bail!(NO_PLACES)
    }
    /// Copies the files of the disk, which may be attached, to `PlacePaths::returning`, and
    /// compares the contents.
    fn copy_out(&mut self, _place: &Place, _disk: DiskId) -> Result<u64> {
        bail!(NO_PLACES)
    }
    /// Deletes the originals that were copied. A file that is new, or was changed since then,
    /// stays. Returns how many stayed.
    fn delete_originals(&mut self, _place: &Place) -> Result<u64> {
        bail!(NO_PLACES)
    }

    /// At a start: puts the originals out of use, compares them with the list of `copy_in`, and
    /// copies again what differs. On success nobody uses the originals until they are hidden.
    fn catch_up(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// The same for `copy_out`, with the disk closed.
    fn catch_up_out(&mut self, _place: &Place, _disk: DiskId) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// Gives the letter back after a `catch_up` that failed or was cut. Nothing to do for a folder.
    fn show_originals(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }

    /// Fails if `copy_out` would run out of space. Changes nothing.
    fn check_copy_out(&self, _place: &Place, _disk: DiskId) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// Moves the files of `copy_out` to where the originals were. They take the place of old
    /// originals, but a file that was changed there since the move is kept too. Then shows them at
    /// the letter or folder. Called at every start for a drive that is back, so it must be quick
    /// and succeed when nothing is left to move.
    fn put_back(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// Stops a copy that still runs, and deletes the folder of `store::PlacePaths`. Never deletes
    /// originals, or files that were not put back.
    fn delete_place_files(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }

    // A folder on C: has no disks. The running Windows has a link to a copy on the real disk, at
    // `PlacePaths::folder`. The functions above that are used for it mean:
    // - `folder_facts`: free space is that of the real disk.
    // - `place_facts`: `attached` is whether the path shows this copy. `found` is false while the
    //   folder is out of its place, see `link`, also if a new folder was made there meanwhile.
    // - `copy_in`: makes the copy, with the permissions of the folder.
    // - `check_copy_out`, `copy_out`: into the running Windows, out of sight, on the same volume as
    //   the folder. Disk 0 means the copy.
    // - `delete_originals`: deletes the copy. Returns 0.
    // - `delete_place_files`: deletes a copy that was never shown.

    /// The folders on C: that setup kept outside. `None` if this build cannot change folders on C:.
    fn setup_folders(&self) -> Result<Option<Vec<String>>> {
        Ok(None)
    }
    /// At a start: copies what changed in the folder since `copy_in` and compares, then puts the
    /// link in place of the folder, then deletes the folder. Once the folder is out of its place,
    /// nothing is copied any more. After an error the folder is where it was, or the link is there,
    /// or `found` is false. A new folder that a program made in the gap is set aside, never deleted.
    fn link(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// The same for `copy_out`, back to an ordinary folder. Never changes the copy. Once the link
    /// is gone, nothing is copied any more, because the folder may have newer files.
    fn unlink(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// Stops a `copy_out` that still runs, and deletes what it made.
    fn cancel_copy_out(&mut self, _place: &Place) -> Result<()> {
        bail!(NO_PLACES)
    }
    /// For uninstall: moves the copy to `C:\Files kept by Rewind\<number> <folder name>`, or a
    /// similar name that is free. Returns the path, also if it was moved before.
    fn keep_copy(&mut self, _place: &Place) -> Result<String> {
        bail!(NO_PLACES)
    }
}

const NO_PLACES: &str = "This build cannot freeze other drives and folders";
