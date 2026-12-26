//! Drives and folders other than Windows itself. Which disk of a place is shown follows only from
//! the saved state, so one save changes Windows and every place together.
//!
//! Rollback takes a frozen place back to how it was in that version of Windows, but never to
//! before it was last set to FROZEN.

use crate::engine::{facts, finish, refuse};
use crate::outside;
use crate::platform::Platform;
use crate::status::{Drive, DriveMode, Folder, Outcome, Protection, Status};
use crate::types::{
    Booted, DiskId, DriveFacts, LayerId, Link, Mode, Place, PlaceDisk, PlaceFacts, PlaceId, Stage,
    State, Target, Work,
};
use anyhow::{Context, Result, ensure};
use std::fmt;

pub(crate) const GB: u64 = 1 << 30;
/// Left free on a volume on top of what is copied there.
const SPARE_GB: u64 = 10;
/// With less than this, a disk of Rewind may stop taking changes.
const LOW_GB: u64 = 2;
const MAX_FOLDERS: usize = 16;

pub(crate) const NOT_THAWED: &str =
    "Thaw the PC first. Files can be moved in and out of Rewind only while it is THAWED.";
pub(crate) const ONLY_IN_SETUP: &str = "This can be changed only during setup in this version.";
pub(crate) const NOT_LISTED: &str = "This folder is not on the list any more.";
pub(crate) const COPYING: &str =
    "The files are being copied. You can keep working. Restart the PC when it is done.";

impl Target {
    pub fn letter(&self) -> char {
        match self {
            Target::Drive(letter) => *letter,
            Target::Folder(path) => path.chars().next().unwrap_or('?'),
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Target::Drive(letter) => write!(f, "{letter}:"),
            Target::Folder(path) => f.write_str(path),
        }
    }
}

impl Stage {
    /// Whether the files of the place are in its virtual disks.
    pub fn on_disk(self) -> bool {
        !matches!(self, Stage::Copying | Stage::Copied | Stage::Returned)
    }
}

impl Place {
    /// The disk and everything beneath it, newest first.
    pub fn chain(&self, disk: DiskId) -> Vec<DiskId> {
        let parent = |id: &DiskId| self.disks.iter().find(|d| d.id == *id)?.parent;
        std::iter::successors(Some(disk), parent).collect()
    }

    fn is_drive(&self) -> bool {
        matches!(self.target, Target::Drive(_))
    }

    /// Layer numbers are used again, and must not find anything of the old layer then.
    pub(crate) fn forget_layers(&mut self, keep: &[LayerId]) {
        let kept = |id: &LayerId| keep.contains(id);
        for disk in &mut self.disks {
            disk.layer = disk.layer.filter(kept);
        }
        if let Some(link) = &mut self.link {
            (link.from, link.until) = (link.from.filter(kept), link.until.filter(kept));
        }
    }

    /// Disks that no version of Windows shows any more, newest first.
    fn unused(&self) -> Vec<DiskId> {
        let shown = self.disks.iter().filter(|d| d.layer.is_some());
        let shown = shown.map(|d| d.id).chain([self.floor]);
        let used: Vec<_> = shown.flat_map(|id| self.chain(id)).collect();
        let all = self.disks.iter().map(|d| d.id);
        let mut unused: Vec<_> = all.filter(|id| !used.contains(id)).collect();
        unused.sort_by(|a, b| b.cmp(a));
        unused
    }
}

impl State {
    pub fn place(&self, id: PlaceId) -> Option<&Place> {
        self.places.iter().find(|p| p.id == id)
    }

    fn drive(&self, letter: char) -> Option<&Place> {
        self.places
            .iter()
            .find(|p| p.target == Target::Drive(letter))
    }

    /// The disk with the files of a place as they belong to a layer of Windows.
    pub fn place_disk(&self, place: &Place, layer: LayerId) -> DiskId {
        let own = |layer| place.disks.iter().find(|d| d.layer == Some(layer));
        let own = self.chain(layer).into_iter().find_map(own);
        own.map_or(place.floor, |d| d.id)
    }

    /// Whether files saved to the drive stay there, now and after the next start.
    fn keeps_files(&self, letter: char) -> bool {
        self.drive(letter).is_none_or(|d| {
            let always = [d.mode, d.next_mode] == [DriveMode::AlwaysThawed; 2];
            d.stage == Stage::Returned || (d.stage.on_disk() && always)
        })
    }
}

/// The layer that the running Windows is or was made from, and whether changes to it are kept.
pub(crate) fn running(state: &State, booted: Booted) -> (LayerId, bool) {
    match booted {
        Booted::Layer(id) => {
            let kept = matches!(state.mode, Mode::Maintenance(n) | Mode::Commit(n) if n == id);
            (id, kept)
        }
        Booted::Session(_) => (state.session_layer, false),
        Booted::Original => (state.layer(), false),
    }
}

/// Whether this Windows is the one that the mode asks for, so that places may change with it.
fn settled(state: &State, booted: Booted) -> bool {
    let (layer, kept) = running(state, booted);
    kept || state.mode == Mode::Frozen(layer)
}

/// Shows every place at a start of Windows. Returns what the owner must know. A place that fails
/// does not hold up Windows or the others.
pub(crate) fn start(p: &mut dyn Platform, booted: Booted) -> Result<Vec<String>> {
    let mut places = p.load_state()?.places;
    // A folder can be on a drive that is a virtual disk itself.
    places.sort_by_key(|p| !p.is_drive());
    let mut problems = vec![];
    let mut gone = vec![];
    for place in places {
        let (id, target) = (place.id, &place.target);
        if place.link.is_some() {
            if let Err(e) = outside::start(p, id, booted) {
                problems.push(format!("{target} could not be moved: {e:#}."));
            }
            continue;
        }
        if gone.contains(&target.letter()) {
            problems.push(format!("{target}: its drive is not available."));
            continue;
        }
        // The owner may take a drive out of the PC that has nothing to do with Rewind any more.
        if place.stage == Stage::Returned && !p.place_facts(&place).is_ok_and(|f| f.found) {
            continue;
        }
        if let Err(e) = switch(p, id, booted) {
            problems.push(format!(
                "{target} stays as it was, because it could not be switched: {e:#}."
            ));
        }
        if let Err(e) = show(p, id, booted) {
            problems.push(format!(
                "{target} is not available: {e:#}. Its files were not changed."
            ));
            if place.is_drive() {
                gone.push(target.letter());
            }
            hide(p, id);
        } else if let Err(e) = delete_unused(p, id) {
            problems.push(format!(
                "{target} works, but old files could not be deleted: {e:#}."
            ));
        }
    }
    Ok(problems)
}

/// For when Windows itself could not be prepared: at least nobody works with old originals.
pub(crate) fn hide_all(p: &mut dyn Platform) {
    for place in p.load_state().map(|s| s.places).unwrap_or_default() {
        hide(p, place.id);
    }
}

fn hide(p: &mut dyn Platform, id: PlaceId) {
    if let Ok(state) = p.load_state()
        && let Some(place) = state
            .place(id)
            .filter(|p| p.stage.on_disk() && p.link.is_none())
    {
        let _ = p.hide_originals(place);
    }
}

/// Finishes a move in or out. Until the save, the files stay where they were.
fn switch(p: &mut dyn Platform, id: PlaceId, booted: Booted) -> Result<()> {
    let state = p.load_state()?;
    let Some(place) = state.place(id).filter(|_| settled(&state, booted)) else {
        return Ok(());
    };
    let stage = match place.stage {
        Stage::Copied => {
            p.catch_up(place)?;
            Stage::Moved
        }
        Stage::CopiedOut => {
            let (layer, _) = running(&state, booted);
            p.catch_up_out(place, state.place_disk(place, layer))?;
            Stage::Returned
        }
        _ => return Ok(()),
    };
    save(
        p,
        Place {
            stage,
            ..place.clone()
        },
    )
}

fn show(p: &mut dyn Platform, id: PlaceId, booted: Booted) -> Result<()> {
    let state = p.load_state()?;
    let Some(mut place) = state.place(id).cloned() else {
        return Ok(());
    };
    match place.stage {
        Stage::Copying | Stage::Copied => return p.show_originals(&place),
        Stage::Returned => {
            p.put_back(&place)?;
            p.delete_place_files(&place)?;
            return if place.is_drive() {
                Ok(())
            } else {
                forget(p, id)
            };
        }
        _ => {}
    }
    let (layer, kept) = running(&state, booted);
    let disk = state.place_disk(&place, layer);
    if place.mode != place.next_mode && settled(&state, booted) {
        if place.next_mode == DriveMode::AlwaysThawed {
            // This disk is written from now on, so older versions of the place end here.
            place.floor = disk;
            place.disks.iter_mut().for_each(|d| d.layer = None);
        }
        place.mode = place.next_mode;
        save(p, place.clone())?;
    }
    let own = place.disks.iter().any(|d| d.layer == Some(layer));
    match (place.mode, kept) {
        (DriveMode::AlwaysThawed, _) => p.attach(&place, place.floor)?,
        (DriveMode::Frozen, false) => p.attach_throwaway(&place, disk)?,
        (DriveMode::Frozen, true) if own => p.attach(&place, disk)?,
        (DriveMode::Frozen, true) => {
            let new = place.disks.iter().map(|d| d.id + 1).max().unwrap_or(0);
            p.create_place_disk(&place, new, disk)?;
            place.disks.push(PlaceDisk {
                id: new,
                parent: Some(disk),
                layer: Some(layer),
            });
            // Saved before anything is written to it, because an unknown disk is made again.
            save(p, place.clone())?;
            p.attach(&place, new)?;
        }
    }
    place.stage = match place.stage {
        Stage::Moved => Stage::Working,
        Stage::Working => Stage::Proven,
        _ => return Ok(()),
    };
    save(p, place)
}

fn delete_unused(p: &mut dyn Platform, id: PlaceId) -> Result<()> {
    let state = p.load_state()?;
    let Some(mut place) = state.place(id).filter(|p| p.stage.on_disk()).cloned() else {
        return Ok(());
    };
    let unused = place.unused();
    if unused.is_empty() {
        return Ok(());
    }
    for disk in &unused {
        p.delete_place_disk(&place, *disk)?;
    }
    place.disks.retain(|d| !unused.contains(&d.id));
    save(p, place)
}

/// Loads the state again each time, because long work goes on next to the owner's commands.
pub(crate) fn save(p: &mut dyn Platform, place: Place) -> Result<()> {
    let mut state = p.load_state()?;
    let old = state.places.iter_mut().find(|old| old.id == place.id);
    *old.context("The place is not listed")? = place;
    p.save_state(&state)
}

pub(crate) fn forget(p: &mut dyn Platform, id: PlaceId) -> Result<()> {
    let mut state = p.load_state()?;
    state.places.retain(|place| place.id != id);
    p.save_state(&state)
}

/// Freezes a drive or sets it to Always THAWED. The first freeze only orders the copy.
pub fn set_drive(
    p: &mut dyn Platform,
    letter: char,
    mode: DriveMode,
    restart: bool,
) -> Result<Outcome> {
    let letter = letter.to_ascii_uppercase();
    if !letter.is_ascii_uppercase() {
        return refuse("A drive is one letter, such as D.");
    }
    let (state, booted, _) = facts(p)?;
    let moving = |f: &&Place| {
        let leaving = matches!(f.stage, Stage::CopyingOut | Stage::CopiedOut);
        !f.is_drive() && f.target.letter() == letter && (leaving || !f.stage.on_disk())
    };
    if mode == DriveMode::Frozen
        && let Some(folder) = state.places.iter().find(moving)
    {
        return refuse(&format!(
            "{} is still being moved. Wait until it is done and restart the PC first.",
            folder.target
        ));
    }
    match state.drive(letter).cloned() {
        Some(drive) if drive.stage != Stage::Returned => {
            set(p, &state, booted, drive, mode, restart)
        }
        _ if mode == DriveMode::AlwaysThawed => already(&Target::Drive(letter), mode),
        returned => {
            if !may_move(&state, booted) {
                return refuse(NOT_THAWED);
            }
            let facts = p.drive_facts(letter)?;
            if let Some(reason) = cannot_freeze_drive(&facts) {
                return refuse(&reason);
            }
            if let Some(old) = &returned {
                // An uninstall that was cut short can have left files to put back.
                p.put_back(old)?;
                p.delete_place_files(old)?;
            }
            let used = facts.size_bytes.saturating_sub(facts.free_bytes);
            order_copy(p, state, booted, Target::Drive(letter), facts.volume, used)
        }
    }
}

/// Lists a folder and freezes it. Never restarts, because the copy comes first.
pub fn add_folder(
    p: &mut dyn Platform,
    path: &str,
    mode: DriveMode,
    _restart: bool,
) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    let mut listed = outside::setup_folders(p, &state)?;
    let folders = state.places.iter().filter(|f| !f.is_drive());
    let folders = folders.filter(|f| f.link.is_none() || f.shown(&state, booted));
    listed.extend(folders.map(|f| f.target.to_string()));
    let path = match check_folder(path, &listed) {
        Ok(path) => path,
        Err(reason) => return refuse(&reason),
    };
    let letter = Target::Folder(path.clone()).letter();
    match (letter, mode) {
        ('C', DriveMode::Frozen) => {
            return refuse("C: is wiped at every restart already, with every folder on it.");
        }
        ('C', DriveMode::AlwaysThawed) if p.setup_folders()?.is_none() => {
            return refuse(ONLY_IN_SETUP);
        }
        ('C', DriveMode::AlwaysThawed) if outside::thawed(&state, booted).is_none() => {
            return refuse(NOT_THAWED);
        }
        ('C', DriveMode::AlwaysThawed) => {}
        _ if !state.keeps_files(letter) => {
            return refuse(&format!(
                "{letter}: is FROZEN or changing. A folder on it can be added only while {letter}: is Always THAWED."
            ));
        }
        (_, DriveMode::AlwaysThawed) => {
            return refuse(&format!(
                "{letter}: is Always THAWED, so this folder is never wiped anyway."
            ));
        }
        _ if !may_move(&state, booted) => return refuse(NOT_THAWED),
        _ => {}
    }
    if letter != 'C'
        && let Some(reason) = wrong_kind(&p.drive_facts(letter)?)
    {
        return refuse(&reason);
    }
    let facts = p.folder_facts(&path)?;
    // The real name can differ from what was typed.
    let path = match check_folder(&facts.path, &listed) {
        Ok(path) => path,
        Err(reason) => return refuse(&reason),
    };
    let no_space = || no_space(facts.size_bytes, facts.free_bytes, &path);
    if let Some(reason) = facts.other_reason.clone().or_else(no_space) {
        return refuse(&reason);
    }
    order_copy(
        p,
        state,
        booted,
        Target::Folder(path),
        facts.volume,
        facts.size_bytes,
    )
}

pub fn set_folder(
    p: &mut dyn Platform,
    id: PlaceId,
    mode: DriveMode,
    restart: bool,
) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    match outside::listed_folder(p, &state, booted, id)? {
        Some(folder) if folder.link.is_some() => outside::set(p, &state, booted, folder, mode),
        Some(folder) => set(p, &state, booted, folder, mode, restart),
        None => outside::not_listed(p, &state, id),
    }
}

/// Takes a folder off the list. Its files stay in the folder.
pub fn remove_folder(p: &mut dyn Platform, id: PlaceId, restart: bool) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    let Some(folder) = outside::listed_folder(p, &state, booted, id)? else {
        return outside::not_listed(p, &state, id);
    };
    let letter = folder.target.letter();
    match folder.stage {
        Stage::Copying | Stage::Copied | Stage::Returned => return cancel(p, folder),
        Stage::CopiedOut => return finish(p, vec![], restart, "The files are copied back."),
        Stage::CopyingOut if folder.failed.is_none() => {
            return done("The files are still being copied back.");
        }
        Stage::Cleaning if folder.failed.is_none() => {
            return refuse("Its old files are being deleted. Try again when that is done.");
        }
        Stage::Moved if folder.link.is_some() => {
            return refuse("It is still being moved. Restart the PC first.");
        }
        _ => {}
    }
    let only_thawed = folder.link.is_some() && outside::thawed(&state, booted).is_none();
    if only_thawed || !may_move(&state, booted) {
        return refuse(NOT_THAWED);
    }
    if !state.keeps_files(letter) {
        return refuse(&format!(
            "Files put on {letter}: now would be wiped. Set {letter}: to Always THAWED and restart the PC first."
        ));
    }
    p.check_copy_out(&folder, state.place_disk(&folder, state.layer()))?;
    let folder = outside::enlist(p, folder)?;
    save(
        p,
        Place {
            stage: Stage::CopyingOut,
            failed: None,
            ..folder
        },
    )?;
    done("The files are being copied back. Restart the PC when that is done.")
}

pub fn clean_drive(p: &mut dyn Platform, letter: char) -> Result<Outcome> {
    let drive = p.load_state()?.drive(letter.to_ascii_uppercase()).cloned();
    clean(p, drive)
}

pub fn clean_folder(p: &mut dyn Platform, id: PlaceId) -> Result<Outcome> {
    let state = p.load_state()?;
    let folder = state.place(id).filter(|f| !f.is_drive()).cloned();
    clean(p, folder)
}

fn clean(p: &mut dyn Platform, place: Option<Place>) -> Result<Outcome> {
    let Some(place) = place else {
        return refuse("There are no old files.");
    };
    if let Err(reason) = can_clean(&place, p.place_facts(&place)?) {
        return refuse(reason);
    }
    save(
        p,
        Place {
            stage: Stage::Cleaning,
            failed: None,
            ..place
        },
    )?;
    done("The old files are being deleted.")
}

/// Also decides whether `status` offers it.
fn can_clean(place: &Place, facts: PlaceFacts) -> std::result::Result<(), &'static str> {
    match place.stage {
        _ if place.link.is_some() => Err("There are no old files."),
        Stage::Cleaned => Err("There are no old files."),
        Stage::Cleaning if place.failed.is_none() => {
            Err("The old files are being deleted already.")
        }
        Stage::Proven | Stage::Cleaning if !(facts.found && facts.attached) => {
            Err("Not now, because the current files cannot be opened. The old ones may be needed.")
        }
        Stage::Proven | Stage::Cleaning => Ok(()),
        Stage::Moved | Stage::Working => {
            Err("Too early. Restart the PC once more and check the files first.")
        }
        _ => Err("The old files are still in use."),
    }
}

/// The next long work, if there is any. To be asked after every start and every command.
pub fn next_work(p: &dyn Platform) -> Result<Option<(Place, Work)>> {
    let state = p.load_state()?;
    let booted = p.booted()?;
    for place in state.places.iter().filter(|p| p.failed.is_none()) {
        if place.link.is_some() && !outside::may_work(place, &state, booted) {
            continue;
        }
        let work = match place.stage {
            Stage::Copying => Work::CopyIn,
            Stage::CopyingOut => Work::CopyOut(state.place_disk(place, state.layer())),
            Stage::Cleaning => Work::DeleteOriginals,
            _ => continue,
        };
        let ready = |f: PlaceFacts| f.found && (f.attached || work != Work::DeleteOriginals);
        if place.link.is_some() || p.place_facts(place).is_ok_and(ready) {
            return Ok(Some((place.clone(), work)));
        }
    }
    Ok(None)
}

/// Notes the result of [`next_work`]. Changes nothing if the place was cancelled meanwhile.
pub fn work_finished(p: &mut dyn Platform, id: PlaceId, result: Result<u64>) -> Result<Outcome> {
    let state = p.load_state()?;
    let working = |p: &&Place| {
        p.failed.is_none()
            && matches!(
                p.stage,
                Stage::Copying | Stage::CopyingOut | Stage::Cleaning
            )
    };
    let Some(mut place) = state.place(id).filter(working).cloned() else {
        return done("This was cancelled.");
    };
    let target = place.target.clone();
    let number = match result {
        Ok(number) => number,
        Err(e) => {
            place.failed = Some(format!("{e:#}"));
            let message = failure(&place).unwrap_or_default();
            save(p, place)?;
            return refuse(&message);
        }
    };
    let message = match place.stage {
        Stage::Copying => {
            place.stage = Stage::Copied;
            if place.link.is_none() {
                place.old_bytes = number;
            }
            format!("The files of {target} are copied. Restart the PC to finish.")
        }
        Stage::CopyingOut => {
            place.stage = Stage::CopiedOut;
            format!("The files of {target} are copied back. Restart the PC to finish.")
        }
        _ if place.link.is_some() => {
            forget(p, id)?;
            return done(&format!("The old copy of {target} is deleted."));
        }
        _ => {
            (place.stage, place.old_bytes) = (Stage::Cleaned, 0);
            match number {
                0 => format!("The old files of {target} are deleted."),
                n => format!(
                    "The old files of {target} are deleted, except {n} that were added or changed \
                     after the move. The original Windows shows them."
                ),
            }
        }
    };
    save(p, place)?;
    done(&message)
}

/// Does all long work now. For setup, where waiting is fine.
pub fn finish_work(p: &mut dyn Platform) -> Result<Outcome> {
    let mut messages = vec![];
    let mut ok = true;
    while let Some((place, work)) = next_work(p)? {
        let result = match work {
            Work::CopyIn => p.copy_in(&place),
            Work::CopyOut(disk) => p.copy_out(&place, disk),
            Work::DeleteOriginals => p.delete_originals(&place),
        };
        let outcome = work_finished(p, place.id, result)?;
        ok &= outcome.ok;
        messages.push(outcome.message);
    }
    Ok(Outcome {
        ok,
        message: messages.join(" "),
        will_restart: false,
    })
}

/// Puts the files of every frozen drive and folder back on its real volume. Uninstall must stop if
/// this fails. For folders on C:, see [`outside::keep_copies`].
pub fn return_places(p: &mut dyn Platform) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    if booted != Booted::Original {
        return refuse("This works only from the original Windows.");
    }
    let mut places = state.places.clone();
    places.retain(|p| p.link.is_none());
    // The files of a folder go onto the drive after the drive's own files are back.
    places.sort_by_key(|p| !p.is_drive());
    let disk = |place: &Place| state.place_disk(place, state.layer());
    for place in places.iter().filter(|p| p.stage.on_disk()) {
        p.check_copy_out(place, disk(place))
            .with_context(|| place.target.to_string())?;
    }
    for mut place in places {
        let target = place.target.to_string();
        if place.stage.on_disk() {
            p.copy_out(&place, disk(&place))
                .with_context(|| target.clone())?;
        }
        if place.stage != Stage::Returned {
            (place.stage, place.failed) = (Stage::Returned, None);
            save(p, place.clone())?;
        }
        p.put_back(&place).with_context(|| target.clone())?;
        p.delete_place_files(&place).context(target)?;
    }
    done("The files of all drives and folders are back.")
}

fn set(
    p: &mut dyn Platform,
    state: &State,
    booted: Booted,
    place: Place,
    mode: DriveMode,
    restart: bool,
) -> Result<Outcome> {
    match (place.stage, mode) {
        (Stage::CopyingOut | Stage::CopiedOut | Stage::Returned, _) => refuse(&format!(
            "{} is being taken off the list. Restart the PC to finish.",
            place.target
        )),
        (Stage::Copying | Stage::Copied, DriveMode::AlwaysThawed) => cancel(p, place),
        (Stage::Copied, DriveMode::Frozen) => finish(p, vec![], restart, "The files are copied."),
        (Stage::Copying, DriveMode::Frozen) => {
            if place.failed.is_some() {
                if !may_move(state, booted) {
                    return refuse(NOT_THAWED);
                }
                save(
                    p,
                    Place {
                        failed: None,
                        ..place
                    },
                )?;
            }
            done(COPYING)
        }
        _ if place.next_mode == mode => already(&place.target, mode),
        _ => {
            let message = format!("{} is {} from the next start.", place.target, words(mode));
            save(
                p,
                Place {
                    next_mode: mode,
                    ..place
                },
            )?;
            finish(p, vec![], restart, &message)
        }
    }
}

fn order_copy(
    p: &mut dyn Platform,
    mut state: State,
    booted: Booted,
    target: Target,
    volume: String,
    size_bytes: u64,
) -> Result<Outcome> {
    let link = outside::thawed(&state, booted)
        .filter(|_| target.letter() == 'C')
        .map(|layer| Link {
            from: Some(layer),
            until: None,
            setup: false,
        });
    let (mode, disks) = match link {
        Some(_) => (DriveMode::AlwaysThawed, vec![]),
        None => {
            state.places.retain(|p| p.target != target);
            let base = PlaceDisk {
                id: 0,
                parent: None,
                layer: None,
            };
            (DriveMode::Frozen, vec![base])
        }
    };
    state.places.push(Place {
        id: state.next_place,
        target,
        volume,
        stage: Stage::Copying,
        mode,
        next_mode: mode,
        disks,
        floor: 0,
        size_bytes,
        old_bytes: 0,
        failed: None,
        link,
    });
    state.next_place += 1;
    p.save_state(&state)?;
    done(COPYING)
}

/// Only before the switch: the originals are still in use, and nothing but the copy goes.
pub(crate) fn cancel(p: &mut dyn Platform, mut place: Place) -> Result<Outcome> {
    (place.stage, place.failed) = (Stage::Returned, None);
    save(p, place.clone())?;
    p.delete_place_files(&place)?;
    if !place.is_drive() {
        forget(p, place.id)?;
    }
    done(&format!(
        "Cancelled. The files of {} stay as they are.",
        place.target
    ))
}

fn may_move(state: &State, booted: Booted) -> bool {
    booted == Booted::Original || running(state, booted).1
}

pub(crate) fn done(message: &str) -> Result<Outcome> {
    Ok(Outcome {
        ok: true,
        message: message.into(),
        will_restart: false,
    })
}

pub(crate) fn already(target: &Target, mode: DriveMode) -> Result<Outcome> {
    done(&format!("{target} is already {}.", words(mode)))
}

fn words(mode: DriveMode) -> &'static str {
    match mode {
        DriveMode::Frozen => "FROZEN",
        DriveMode::AlwaysThawed => "Always THAWED",
    }
}

/// Why a drive cannot be frozen, in words for the owner.
pub fn cannot_freeze_drive(facts: &DriveFacts) -> Option<String> {
    if facts.system {
        return Some("Windows or Rewind itself is on this drive.".into());
    }
    // An earlier copy that was interrupted is used again, so it counts as free.
    let free = facts.free_bytes + facts.rewind_bytes;
    let files = facts.size_bytes.saturating_sub(free);
    wrong_kind(facts)
        .or_else(|| facts.other_reason.clone())
        .or_else(|| no_space(files, free, &format!("{}:", facts.letter)))
}

fn wrong_kind(facts: &DriveFacts) -> Option<String> {
    let reason = if !facts.fixed {
        "Only drives inside the PC can be frozen, not USB, network or CD drives."
    } else if !facts.ntfs {
        "The drive must be formatted with NTFS."
    } else if facts.bitlocker {
        "The drive is encrypted with BitLocker."
    } else {
        return None;
    };
    Some(reason.into())
}

fn no_space(files: u64, free: u64, target: &str) -> Option<String> {
    let (needed, free) = (files.div_ceil(GB) + SPARE_GB, free / GB);
    let reason =
        format!("{target} needs {needed} GB of free space to copy its files, and has {free} GB.");
    (free < needed).then_some(reason)
}

/// Checks a folder without looking at the disk, and returns its path in one common form.
pub fn check_folder(path: &str, listed: &[String]) -> std::result::Result<String, String> {
    let path = path.replace('/', r"\");
    let mut parts = path.trim_end_matches('\\').split('\\');
    let drive = parts.next().unwrap_or_default().to_ascii_uppercase();
    if !matches!(drive.as_bytes(), [b'A'..=b'Z', b':']) {
        return Err(r"Give the full path of a folder, such as D:\Docs.".into());
    }
    let parts: Vec<_> = parts.collect();
    if parts.is_empty() {
        return Err(format!(
            "{drive} is a whole drive. Change the setting of the drive instead."
        ));
    }
    let odd = |part: &&str| {
        part.is_empty()
            || part.ends_with(['.', ' '])
            || part.contains(|c: char| c.is_control() || r#"<>:"|?*"#.contains(c))
    };
    if parts.iter().any(odd) {
        return Err(format!("{path} is not a folder that Rewind can use."));
    }
    let path = format!(r"{drive}\{}", parts.join(r"\"));
    let system = match parts[0].to_lowercase().as_str() {
        "windows" | "programdata" | "rewind" | "recovery" | "boot" | "efi" => true,
        "$recycle.bin" | "system volume information" => true,
        "users" => parts.len() <= 2,
        first => first.starts_with("program files"),
    };
    if system {
        return Err(format!(
            "{path} belongs to Windows or Rewind and cannot have its own setting."
        ));
    }
    let within = |a: &str, b: &str| {
        let folder = |path: &str| format!(r"{}\", path.to_lowercase());
        folder(a).starts_with(&folder(b))
    };
    if let Some(other) = listed.iter().find(|o| within(&path, o) || within(o, &path)) {
        return Err(format!(
            "{other} is on the list already. A folder on the list cannot be inside another one."
        ));
    }
    if listed.len() >= MAX_FOLDERS {
        return Err(format!("At most {MAX_FOLDERS} folders can be on the list."));
    }
    Ok(path)
}

pub(crate) fn failure(place: &Place) -> Option<String> {
    let reason = place.failed.as_ref()?;
    let (what, retry) = match place.stage {
        Stage::Copying if place.link.is_some() => (
            "is not Always THAWED, because its files could not be copied",
            "Choose Always THAWED again to retry, or take it off the list to cancel.",
        ),
        Stage::CopyingOut if place.link.is_some() => (
            "could not be copied back",
            "Take it off the list again to retry, or choose Always THAWED to keep it.",
        ),
        Stage::Cleaning if place.link.is_some() => (
            "still has an old copy that could not be deleted",
            "Try again.",
        ),
        Stage::Copying => (
            "is not FROZEN, because its files could not be copied",
            "Choose FROZEN again to retry, or Always THAWED to cancel.",
        ),
        Stage::CopyingOut => (
            "could not be copied back",
            "Take it off the list again to retry.",
        ),
        _ => (
            "still has old files that could not be deleted",
            "Try again.",
        ),
    };
    Some(format!("{} {what}: {reason}. {retry}", place.target))
}

fn problem(place: &Place, facts: PlaceFacts) -> Option<String> {
    let target = &place.target;
    if place.stage == Stage::Returned {
        None
    } else if !facts.found && place.link.is_none() {
        Some(format!(
            "{target} is missing. Check that its disk is connected, then restart the PC."
        ))
    } else if place.stage.on_disk() && !facts.attached {
        Some(format!(
            "{target} could not be opened. Its files were not changed. Restart the PC."
        ))
    } else if place.failed.is_some() {
        failure(place)
    } else if place.stage.on_disk() && facts.free_bytes < LOW_GB * GB {
        Some(format!("The disk of {target} is almost full."))
    } else {
        None
    }
}

fn note(place: &Place, original: bool) -> Option<String> {
    let note = match place.stage {
        _ if place.failed.is_some() => return failure(place),
        Stage::Copying if place.link.is_some() => {
            "Its files are being copied. It is not Always THAWED yet. You can keep working."
        }
        Stage::Copied | Stage::Moved if place.link.is_some() => {
            "Its files are copied. It is not Always THAWED until you restart the PC."
        }
        Stage::Copying => "Its files are being copied. It is not FROZEN yet. You can keep working.",
        Stage::Copied => "Its files are copied. It is not FROZEN until you restart the PC.",
        Stage::Returned => return None,
        _ if original => {
            "This is not up to date here. The current files are visible only inside Rewind."
        }
        Stage::CopyingOut => "Its files are being copied back.",
        Stage::CopiedOut => "Restart the PC to take it off the list.",
        Stage::Cleaning => "Its old files are being deleted.",
        _ => return None,
    };
    Some(note.into())
}

/// The mode now and from the next restart on.
fn modes(place: &Place) -> (DriveMode, DriveMode) {
    use DriveMode::{AlwaysThawed, Frozen};
    match place.stage {
        Stage::Copying | Stage::Returned if place.link.is_some() => (Frozen, Frozen),
        Stage::Copied | Stage::Moved if place.link.is_some() => (Frozen, AlwaysThawed),
        Stage::CopiedOut if place.link.is_some() => (AlwaysThawed, Frozen),
        Stage::Copying | Stage::Returned => (AlwaysThawed, AlwaysThawed),
        Stage::Copied => (AlwaysThawed, Frozen),
        _ => (place.mode, place.next_mode),
    }
}

/// Adds drives and folders to a [`Status`]. `drives` holds every drive except that of Windows,
/// `places` one entry for every place in the state, and `setup_folders` the folders on C: that setup
/// kept outside.
pub fn fill_places(
    status: &mut Status,
    state: Option<&State>,
    drives: &[DriveFacts],
    places: &[(PlaceId, PlaceFacts)],
    setup_folders: &[String],
) {
    let booted = status.booted;
    let original = booted == Booted::Original;
    let listed = state.map_or(&[][..], |s| &s.places);
    let visible = |place: &Place| state.is_some_and(|s| place.shown(s, booted));
    let seen = |place: &Place| {
        let missing = PlaceFacts {
            found: false,
            attached: false,
            free_bytes: 0,
        };
        places
            .iter()
            .find(|(id, _)| *id == place.id)
            .map_or(missing, |(_, facts)| *facts)
    };
    let old_files_gb = |place: &Place| {
        let offered = place.old_bytes > 0 && can_clean(place, seen(place)).is_ok();
        offered.then(|| place.old_bytes.div_ceil(GB))
    };
    let find_drive = |letter| listed.iter().find(|p| p.target == Target::Drive(letter));

    status.drives = (drives.iter())
        .map(|facts| Drive {
            letter: facts.letter,
            label: facts.label.clone(),
            size_gb: facts.size_bytes / GB,
            free_gb: facts.free_bytes / GB,
            mode: DriveMode::AlwaysThawed,
            next_mode: DriveMode::AlwaysThawed,
            prepared: false,
            cannot_freeze: cannot_freeze_drive(facts),
            note: None,
            old_files_gb: None,
        })
        .collect();
    let known = |letter| drives.iter().any(|facts| facts.letter == letter);
    let missing = listed
        .iter()
        .filter(|p| p.is_drive() && p.stage != Stage::Returned);
    let missing = missing
        .map(|p| p.target.letter())
        .filter(|letter| !known(*letter));
    status.drives.extend(missing.map(|letter| Drive {
        letter,
        label: String::new(),
        size_gb: 0,
        free_gb: 0,
        mode: DriveMode::AlwaysThawed,
        next_mode: DriveMode::AlwaysThawed,
        prepared: false,
        cannot_freeze: Some("The drive is missing.".into()),
        note: None,
        old_files_gb: None,
    }));
    for drive in &mut status.drives {
        let Some(place) = find_drive(drive.letter).filter(|p| p.stage != Stage::Returned) else {
            continue;
        };
        if seen(place).found {
            drive.cannot_freeze = None;
        }
        (drive.mode, drive.next_mode) = modes(place);
        drive.prepared = place.stage.on_disk();
        drive.note = note(place, original);
        drive.old_files_gb = old_files_gb(place);
    }

    status.folders = vec![];
    for place in listed {
        let Target::Folder(path) = &place.target else {
            continue;
        };
        if place.link.is_some() && !visible(place) {
            continue;
        }
        let (mode, next_mode) = modes(place);
        let prepared = place.stage.on_disk() && mode == place.mode;
        let drive =
            find_drive(place.target.letter()).map_or(DriveMode::AlwaysThawed, |d| modes(d).0);
        let staying = !matches!(
            place.stage,
            Stage::CopyingOut | Stage::CopiedOut | Stage::Returned
        ) || place.failed.is_some();
        status.folders.push(Folder {
            id: place.id,
            path: path.clone(),
            size_gb: (place.size_bytes > 0).then(|| place.size_bytes.div_ceil(GB)),
            mode,
            next_mode,
            prepared,
            follows_drive: prepared && mode == drive && place.link.is_none(),
            cannot_change: (!staying).then(|| "It is being taken off the list.".into()),
            note: note(place, original),
            old_files_gb: old_files_gb(place),
        });
    }
    let setup = outside::not_enlisted(setup_folders, listed);
    status.folders.extend(setup.map(|(id, path)| Folder {
        id,
        path: path.clone(),
        size_gb: None,
        mode: DriveMode::AlwaysThawed,
        next_mode: DriveMode::AlwaysThawed,
        prepared: true,
        follows_drive: false,
        cannot_change: None,
        note: None,
        old_files_gb: None,
    }));
    status.old_copies = state.map_or(vec![], |s| outside::old_copies(s, booted));

    let problems = listed.iter().filter_map(|p| match p.link {
        Some(_) if !visible(p) || !p.stage.on_disk() => failure(p),
        Some(_) if p.stage == Stage::Moved && seen(p).found => None,
        _ => problem(p, seen(p)),
    });
    let problems: Vec<_> = problems.collect();
    // No service runs in the original Windows, so it is right that nothing is attached there.
    if original || problems.is_empty() {
        return;
    }
    let all: Vec<_> = status.problem.take().into_iter().chain(problems).collect();
    status.problem = Some(all.join(" "));
    if matches!(status.protection, Protection::Frozen | Protection::Thawed) {
        status.protection = Protection::Problem;
    }
}

/// Checks what was read from `state.json`.
pub(crate) fn check(state: &State) -> Result<()> {
    for (index, place) in state.places.iter().enumerate() {
        let known = |id: DiskId| place.disks.iter().any(|d| d.id == id);
        let parents = place
            .disks
            .iter()
            .all(|d| d.parent.is_none_or(|p| p < d.id && known(p)));
        let both = |p: &Place| p.link.is_none() && place.link.is_none();
        let twice = |p: &Place| p.id == place.id || (both(p) && p.target == place.target);
        let once = !state.places[..index].iter().any(twice) && place.id < state.next_place;
        ensure!(
            parents && once && (known(place.floor) || place.link.is_some()),
            "{} is listed wrongly",
            place.target
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_that_cannot_have_a_setting() {
        let ok = |path: &str| check_folder(path, &[]).unwrap();
        assert_eq!(ok(r"d:\Docs\"), r"D:\Docs");
        assert_eq!(ok("D:/School/Year 1"), r"D:\School\Year 1");
        assert_eq!(ok(r"D:\Users\Ann\Desktop"), r"D:\Users\Ann\Desktop");
        assert_eq!(ok(r"D:\Windows Games"), r"D:\Windows Games");
        for bad in [
            "",
            "D",
            "D:",
            r"D:\",
            "Docs",
            r"\Docs",
            r"\\server\share\x",
            r"\\?\D:\Docs",
            r"1:\Docs",
            r"D:\Windows",
            r"d:\WINDOWS\Temp",
            r"D:\Program Files",
            r"D:\Program Files (x86)\Game",
            r"D:\ProgramData\x",
            r"D:\Users",
            r"D:\Users\Ann",
            r"D:\Rewind",
            r"D:\rewind\folders\1",
            r"D:\System Volume Information",
            r"D:\a\..\Windows",
            r"D:\.\Windows",
            r"D:\Windows.",
            r"D:\Windows ",
            r"D:\a\\b",
            r"D:\Docs:stream",
            r"D:\Do*s",
            "D:\\Do\ncs",
        ] {
            assert!(check_folder(bad, &[]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn folders_cannot_overlap_or_be_too_many() {
        let listed = [r"D:\Docs\School".to_string()];
        for bad in [r"D:\docs", r"D:\Docs\school", r"D:\Docs\School\Year 1"] {
            assert!(
                check_folder(bad, &listed).unwrap_err().contains("School"),
                "{bad}"
            );
        }
        assert!(check_folder(r"D:\Docs\School 2", &listed).is_ok());
        let mut many: Vec<_> = (0..15).map(|n| format!(r"D:\{n}")).collect();
        assert!(check_folder(r"D:\new", &many).is_ok());
        many.push(r"D:\15".into());
        assert!(check_folder(r"D:\new", &many).is_err());
    }

    #[test]
    fn drives_that_cannot_be_frozen() {
        let good = DriveFacts {
            letter: 'D',
            label: String::new(),
            volume: String::new(),
            size_bytes: 210 * GB,
            free_bytes: 110 * GB,
            rewind_bytes: 0,
            fixed: true,
            ntfs: true,
            bitlocker: false,
            system: false,
            other_reason: None,
        };
        assert_eq!(cannot_freeze_drive(&good), None);
        // 100 GB of files, and 50 GB of an earlier copy that goes on.
        let half = DriveFacts {
            free_bytes: 60 * GB,
            rewind_bytes: 50 * GB,
            ..good.clone()
        };
        assert_eq!(cannot_freeze_drive(&half), None);
        let full = DriveFacts {
            free_bytes: 104 * GB,
            ..good.clone()
        };
        let reason = "D: needs 116 GB of free space to copy its files, and has 104 GB.";
        assert_eq!(cannot_freeze_drive(&full).unwrap(), reason);
        for bad in [
            DriveFacts {
                fixed: false,
                ..good.clone()
            },
            DriveFacts {
                ntfs: false,
                ..good.clone()
            },
            DriveFacts {
                bitlocker: true,
                ..good.clone()
            },
            DriveFacts {
                system: true,
                ..good.clone()
            },
            DriveFacts {
                other_reason: Some("page file".into()),
                ..good.clone()
            },
        ] {
            assert!(cannot_freeze_drive(&bad).is_some());
        }
    }
}
