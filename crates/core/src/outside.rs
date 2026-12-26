//! Folders on C: that are always thawed. Windows has a link to a copy on the real disk.
//!
//! Each added folder gets a copy with a new number. A copy that was ever shown is deleted only when
//! no layer has a link to it, and the owner confirms. The link is part of the layer that was thawed
//! when it was made, so freeze, discard and rollback need no operation here.

use crate::engine::{facts, refuse};
use crate::places::{
    COPYING, GB, NOT_LISTED, NOT_THAWED, ONLY_IN_SETUP, already, cancel, done, failure, forget,
    running, save,
};
use crate::platform::Platform;
use crate::status::{DriveMode, OldCopy, Outcome};
use crate::types::{Booted, LayerId, Link, Mode, Place, PlaceId, Stage, State, Target};
use anyhow::{Result, ensure};

impl Place {
    /// Whether Windows of this layer has the link, or may have it.
    fn linked_in(&self, state: &State, layer: LayerId) -> bool {
        let chain = state.chain(layer);
        let within = |id: Option<LayerId>| id.is_some_and(|id| chain.contains(&id));
        self.link
            .is_some_and(|link| within(link.from) && !within(link.until))
    }

    /// Whether the running Windows has the link or is getting it.
    pub(crate) fn shown(&self, state: &State, booted: Booted) -> bool {
        self.linked_in(state, running(state, booted).0)
    }

    fn needed(&self, state: &State) -> bool {
        state.layers.iter().any(|l| self.linked_in(state, l.id))
    }

    /// Only the thawed Windows in which this began can finish it.
    fn moving(&self) -> bool {
        use Stage::{Copied, CopiedOut, Copying, CopyingOut, Moved};
        let stages = [Copying, Copied, Moved, CopyingOut, CopiedOut];
        self.link.is_some() && stages.contains(&self.stage)
    }

    fn is_old_copy(&self, state: &State, booted: Booted) -> bool {
        self.link.is_some_and(|link| !link.setup)
            && matches!(self.stage, Stage::Proven | Stage::Cleaning)
            && !self.shown(state, booted)
    }
}

/// The layer that is thawed now, and still will be at the next start.
pub(crate) fn thawed(state: &State, booted: Booted) -> Option<LayerId> {
    match (state.mode, booted) {
        (Mode::Maintenance(n), Booted::Layer(id)) if n == id => Some(n),
        _ => None,
    }
}

/// Why the thawed layer cannot be locked in yet.
pub(crate) fn not_finished(state: &State, layer: LayerId) -> Option<String> {
    let moving = |p: &&Place| p.moving() && p.linked_in(state, layer);
    let place = state.places.iter().find(moving)?;
    Some(failure(place).unwrap_or_else(|| {
        format!(
            "{} is still being moved. Wait until its files are copied and restart the PC. Then choose \"Freeze PC\" again.",
            place.target
        )
    }))
}

/// For when the thawed layer is dropped. A copy that may have been shown stays, and one that was
/// not is deleted at the next start.
pub(crate) fn stop_moving(state: &mut State) {
    for place in state.places.iter_mut().filter(|p| p.moving()) {
        if !matches!(place.stage, Stage::Copying | Stage::Copied) {
            (place.stage, place.failed) = (Stage::Proven, None);
        }
    }
}

pub(crate) fn start(p: &mut dyn Platform, id: PlaceId, booted: Booted) -> Result<()> {
    let state = p.load_state()?;
    let Some(mut place) = state.place(id).cloned() else {
        return Ok(());
    };
    let thawed = thawed(&state, booted);
    match place.stage {
        Stage::Returned => cancel(p, place).map(drop),
        Stage::Copying | Stage::Copied if !place.linked_in(&state, state.layer()) => {
            cancel(p, place).map(drop)
        }
        Stage::Copied | Stage::Moved if thawed.is_some() => {
            if place.stage == Stage::Copied {
                place.stage = Stage::Moved;
                save(p, place.clone())?;
            }
            let linked = p.link(&place);
            let facts = p.place_facts(&place)?;
            place.stage = match &linked {
                Err(_) if facts.attached => Stage::Proven,
                Err(_) if facts.found => Stage::Copied,
                // Out of its place. Only calling `link` again may go on from here.
                Err(_) => return linked,
                Ok(()) => Stage::Proven,
            };
            save(p, place)?;
            linked
        }
        Stage::CopiedOut if thawed.is_some() => {
            p.unlink(&place)?;
            place.stage = Stage::Proven;
            if let Some(link) = &mut place.link {
                link.until = thawed;
            }
            save(p, place)
        }
        _ => Ok(()),
    }
}

/// Whether [`crate::engine::next_work`] may hand it out in this Windows.
pub(crate) fn may_work(place: &Place, state: &State, booted: Booted) -> bool {
    let here = |layer| place.linked_in(state, layer);
    place.stage == Stage::Cleaning || thawed(state, booted).is_some_and(here)
}

/// Folders from setup are not in the state until one is taken off the list. Until then they have
/// numbers from the other end.
pub(crate) fn not_enlisted<'a>(
    folders: &'a [String],
    places: &'a [Place],
) -> impl Iterator<Item = (PlaceId, &'a String)> {
    let enlisted = |path: &str| {
        let same = |p: &Place| p.target.to_string().eq_ignore_ascii_case(path);
        let setup = |p: &Place| p.link.is_some_and(|link| link.setup);
        places.iter().any(|p| setup(p) && same(p))
    };
    let numbered = (0..=PlaceId::MAX).rev().zip(folders);
    numbered.filter(move |(_, path)| !enlisted(path))
}

pub(crate) fn setup_folders(p: &dyn Platform, state: &State) -> Result<Vec<String>> {
    let all = p.setup_folders()?.unwrap_or_default();
    let left = not_enlisted(&all, &state.places);
    Ok(left.map(|(_, path)| path.clone()).collect())
}

/// A folder as the owner sees it on the list now. One from setup may not be in the state yet.
pub(crate) fn listed_folder(
    p: &dyn Platform,
    state: &State,
    booted: Booted,
    id: PlaceId,
) -> Result<Option<Place>> {
    if let Some(place) = state.place(id) {
        let folder = matches!(place.target, Target::Folder(_));
        let shown = place.link.is_none() || place.shown(state, booted);
        return Ok((folder && shown).then(|| place.clone()));
    }
    let folders = p.setup_folders()?.unwrap_or_default();
    let mut left = not_enlisted(&folders, &state.places);
    let found = left.find(|(number, _)| *number == id);
    Ok(found.map(|(_, path)| Place {
        id,
        target: Target::Folder(path.clone()),
        volume: String::new(),
        stage: Stage::Proven,
        mode: DriveMode::AlwaysThawed,
        next_mode: DriveMode::AlwaysThawed,
        disks: vec![],
        floor: 0,
        size_bytes: 0,
        old_bytes: 0,
        failed: None,
        link: Some(Link {
            from: Some(0),
            until: None,
            setup: true,
        }),
    }))
}

pub(crate) fn not_listed(p: &dyn Platform, state: &State, id: PlaceId) -> Result<Outcome> {
    let from_setup = id >= state.next_place && p.setup_folders()?.is_none();
    refuse(if from_setup {
        ONLY_IN_SETUP
    } else {
        NOT_LISTED
    })
}

/// Puts a folder from setup in the state, with a number of its own.
pub(crate) fn enlist(p: &mut dyn Platform, mut place: Place) -> Result<Place> {
    let mut state = p.load_state()?;
    if state.place(place.id).is_none() {
        let setup = place.link.is_some_and(|link| link.setup);
        ensure!(setup, "The place is not listed");
        place.id = state.next_place;
        state.next_place += 1;
        state.places.push(place.clone());
        p.save_state(&state)?;
    }
    Ok(place)
}

pub(crate) fn set(
    p: &mut dyn Platform,
    state: &State,
    booted: Booted,
    mut place: Place,
    mode: DriveMode,
) -> Result<Outcome> {
    if mode == DriveMode::Frozen {
        return refuse(
            "C: is wiped at every restart already, with every folder on it. Take the folder off the list instead.",
        );
    }
    match place.stage {
        Stage::Copying if place.failed.is_some() && thawed(state, booted).is_none() => {
            refuse(NOT_THAWED)
        }
        Stage::Copying => {
            if place.failed.take().is_some() {
                save(p, place)?;
            }
            done(COPYING)
        }
        Stage::CopyingOut => {
            p.cancel_copy_out(&place)?;
            (place.stage, place.failed) = (Stage::Proven, None);
            let message = format!("Cancelled. {} stays Always THAWED.", place.target);
            save(p, place)?;
            done(&message)
        }
        Stage::Copied | Stage::Moved => done("The files are copied. Restart the PC to finish."),
        Stage::CopiedOut | Stage::Returned => refuse(&format!(
            "{} is being taken off the list. Restart the PC to finish.",
            place.target
        )),
        _ => already(&place.target, mode),
    }
}

pub(crate) fn old_copies(state: &State, booted: Booted) -> Vec<OldCopy> {
    let old = state.places.iter().filter(|p| {
        let going = p.stage == Stage::Cleaning && p.failed.is_none();
        p.is_old_copy(state, booted) && !going
    });
    old.map(|place| OldCopy {
        id: place.id,
        path: place.target.to_string(),
        size_gb: Some(place.size_bytes.div_ceil(GB)),
        needed: place.needed(state),
    })
    .collect()
}

/// Deletes a copy that no Windows shows any more.
pub fn delete_copy(p: &mut dyn Platform, id: PlaceId) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    let copy = state.place(id).filter(|p| p.is_old_copy(&state, booted));
    let Some(copy) = copy.cloned() else {
        return refuse(NOT_LISTED);
    };
    if copy.needed(&state) {
        return refuse("Needed for Undo last update. It cannot be deleted now.");
    }
    save(
        p,
        Place {
            stage: Stage::Cleaning,
            failed: None,
            ..copy
        },
    )?;
    done("The old copy is being deleted.")
}

/// For uninstall: moves every copy to where the owner finds it. Only once Rewind's Windows cannot
/// be started any more, and before the state is deleted. Can be repeated after a power cut.
pub fn keep_copies(p: &mut dyn Platform) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    if booted != Booted::Original {
        return refuse("This works only from the original Windows.");
    }
    let mut kept = vec![];
    let copies = state.places.iter();
    for place in copies.filter(|p| p.link.is_some_and(|link| !link.setup)) {
        match place.stage {
            Stage::Copying | Stage::Returned => cancel(p, place.clone()).map(drop)?,
            Stage::Cleaning => {
                p.delete_originals(place)?;
                forget(p, place.id)?;
            }
            _ => kept.push(format!("{} is now {}.", place.target, p.keep_copy(place)?)),
        }
    }
    done(&kept.join(" "))
}
