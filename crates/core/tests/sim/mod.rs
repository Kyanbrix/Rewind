//! A PC whose power can be cut before any platform operation. Panics when a rule of
//! `platform.rs` is broken or when the PC could no longer start.

#![allow(dead_code)] // Each test file uses a part of it.

use anyhow::{Result, bail};
use rewind_core::platform::{CannotLock, NoWayBack, Platform};
use rewind_core::status::{Outcome, Protection, Service};
use rewind_core::store::{Paths, parent_beside};
use rewind_core::types::{
    BootTarget, Booted, DiskId, DriveFacts, FolderFacts, LayerId, Mode, Place, PlaceFacts, PlaceId,
    Session, Stage, State, Target,
};
use rewind_core::{engine, state};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::hash::{DefaultHasher, Hasher};
use std::path::Path;
use std::sync::{LazyLock, Mutex};

pub type Content = BTreeSet<u32>;
pub type Fingerprint = (u64, u64);

pub const GB: u64 = 1 << 30;

/// Written by a customer into every throwaway disk. Must never be seen after a restart.
const JUNK: u32 = 999;
/// In a folder that a program made while the right one was out of its place.
pub const STRAY: u32 = 998;

#[derive(Clone, Debug)]
struct PlaceFile {
    parent: Option<(DiskId, u32)>,
    version: u32,
    content: Content,
    complete: bool,
}

/// What a letter or folder shows right now.
#[derive(Clone, Debug, PartialEq, Eq)]
enum View {
    Nothing,
    Originals,
    Disk(DiskId),
    Throwaway(DiskId, Content),
}

/// A drive or folder. Each file in it holds as many GB as there are entries in its content.
#[derive(Clone, Debug)]
pub struct SimPlace {
    pub originals: Content,
    remembered: Content,
    disks: BTreeMap<DiskId, PlaceFile>,
    returning: Option<(Content, bool)>,
    /// The original folder was moved aside. This is on the real volume, so it outlives a restart.
    aside: bool,
    view: View,
    pub missing: bool,
    pub cannot_attach: bool,
    pub in_use: bool,
    /// Has a file that cannot be copied.
    pub unreadable: bool,
    pub system: bool,
}

/// What a path on C: shows in one Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum OnC {
    Nothing,
    Folder(Content),
    Copy(PlaceId),
}

/// A folder on C: as it is in one layer or session.
#[derive(Clone, Debug)]
struct InWindows {
    shown: OnC,
    /// The folder, on its way out.
    aside: Option<Content>,
    /// The files that come back, and whether they are complete.
    returning: Option<(Content, bool)>,
}

type Folders = BTreeMap<String, InWindows>;

/// A disk file that is a child of a layer. Windows refuses to open it once the layer was written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Link {
    layer: LayerId,
    version: u32,
}

#[derive(Clone, Debug)]
struct LayerDisk {
    parent: Option<Link>,
    version: u32,
    changes: Content,
    /// Drives whose real volume has no letter in the registry of this Windows.
    hidden: BTreeSet<char>,
    folders: Folders,
}

#[derive(Clone, Debug)]
struct SessionDisk {
    link: Link,
    dirty: bool,
    used: bool,
    hidden: BTreeSet<char>,
    folders: Folders,
}

/// What Windows says about a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Right,
    /// As in a build without this question.
    Yes,
    No,
    Error,
}

/// Where the PC came to rest: with changes being kept or not, and what is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rest {
    pub thawed: bool,
    pub content: Content,
    /// For every place, whether changes to it are kept, and what is in it.
    pub places: BTreeMap<String, (bool, Content)>,
}

pub type Command = fn(&mut dyn Platform, bool) -> Result<Outcome>;

#[derive(Clone, Debug)]
pub struct Sim {
    layers: BTreeMap<LayerId, LayerDisk>,
    templates: BTreeMap<LayerId, Link>,
    /// The slow part of `create_template`: the templates that sessions are copied from.
    small: BTreeMap<LayerId, Link>,
    sessions: BTreeMap<u8, SessionDisk>,
    pub state: State,
    default: BootTarget,
    maintenance_entry: Option<LayerId>,
    /// Whether `set_default` also writes the one-time start and the menu. Today it does not.
    has_menu: bool,
    /// The next start goes here without a menu. Any start uses it up, also one that fails.
    once: Option<BootTarget>,
    /// Comes when there is no one-time start.
    menu: Vec<BootTarget>,
    /// What starts from the menu when its first line is not the default. A bit for each time, and
    /// 1 is the first line.
    pub choices: u32,
    /// A locked layer was started, which the menu never offers. The disks made from it are broken.
    started_locked: bool,
    pub booted: Booted,
    /// What the service has noted in this start.
    pub service: Service,
    clean_start: bool,
    /// Operations that still succeed before the power goes. `None` means no cut is planned.
    pub fuse: Option<usize>,
    on: bool,
    rebooting: bool,
    pub ops: usize,
    /// The PC as a power cut before each operation would leave it.
    cuts: Option<Vec<Sim>>,
    /// The boot menu ignores `set_default`.
    pub stuck_default: bool,
    /// Nobody shuts the PC down. The plug is pulled before every start that Rewind did not ask for.
    pub plug_pulled: bool,
    /// Disks at their full size. The disk that Windows runs from grows to it, and only a normal
    /// shutdown shrinks it again.
    full: Vec<Booted>,
    /// Every start since a test cleared this.
    pub started: Vec<Booted>,
    /// Layers that were locked in at their full size. They keep it for good.
    pub locked_large: BTreeSet<LayerId>,
    pub closed_cleanly: Answer,
    /// Sessions, or layers, run a version that does not know `State::close_tries`.
    pub old_sessions: bool,
    pub old_layers: bool,
    pub places: BTreeMap<String, SimPlace>,
    /// Copies of folders on C:, and whether they are complete.
    pub copies: BTreeMap<PlaceId, (Content, bool)>,
    /// Where uninstall put the copies.
    pub kept: BTreeMap<PlaceId, Content>,
    pub setup_folders: Vec<String>,
    /// A build without support for changing folders on C:.
    pub c_is_fixed: bool,
    /// Files in folders on C: are in use, or cannot be read.
    pub c_in_use: bool,
    pub c_unreadable: bool,
    /// The folder on C: cannot be put back after a failed swap.
    pub c_undo_fails: bool,
    /// A program makes a new folder where one is missing, before the service starts.
    pub early_program: bool,
    /// New folders that were in the way. They must be kept.
    pub strays: Vec<Content>,
    /// The owner must be told about exactly these places.
    pub expected_problems: Vec<String>,
    pub refresh_fails: bool,
    /// The thawed layer is damaged.
    pub cannot_lock: bool,
    /// The thawed layer has no room to start again.
    pub no_room: bool,
    /// Whether long work goes on after a start.
    pub worker: bool,
}

fn half(content: &Content) -> Content {
    content.iter().copied().take(content.len() / 2).collect()
}

fn key(session: Session) -> u8 {
    match session {
        Session::A => 0,
        Session::B => 1,
    }
}

impl Sim {
    /// A new install that was started once and is in use by a customer.
    pub fn new() -> Self {
        let link = Link {
            layer: 0,
            version: 0,
        };
        let session = SessionDisk {
            link,
            dirty: false,
            used: false,
            hidden: BTreeSet::new(),
            folders: Folders::new(),
        };
        let mut sim = Sim {
            layers: [(
                0,
                LayerDisk {
                    parent: None,
                    version: 0,
                    changes: Content::new(),
                    hidden: BTreeSet::new(),
                    folders: Folders::new(),
                },
            )]
            .into(),
            templates: [(0, link)].into(),
            small: [(0, link)].into(),
            sessions: [(0, session.clone()), (1, session)].into(),
            state: State::installed(),
            default: BootTarget::Session(Session::A),
            maintenance_entry: None,
            has_menu: false,
            once: None,
            menu: vec![],
            choices: 0,
            started_locked: false,
            booted: Booted::Original,
            service: Service::Working,
            clean_start: true,
            fuse: None,
            on: false,
            rebooting: false,
            ops: 0,
            cuts: None,
            stuck_default: false,
            plug_pulled: false,
            full: vec![],
            started: vec![],
            locked_large: BTreeSet::new(),
            closed_cleanly: Answer::Right,
            old_sessions: false,
            old_layers: false,
            places: BTreeMap::new(),
            copies: BTreeMap::new(),
            kept: BTreeMap::new(),
            setup_folders: vec![],
            c_is_fixed: false,
            c_in_use: false,
            c_unreadable: false,
            c_undo_fails: false,
            early_program: false,
            strays: vec![],
            expected_problems: vec![],
            refresh_fails: false,
            cannot_lock: false,
            no_room: false,
            worker: true,
        };
        assert_eq!(
            sim.start(),
            Some(Rest {
                thawed: false,
                content: Content::new(),
                places: BTreeMap::new(),
            })
        );
        sim
    }

    /// Also has these drives and folders, not in Rewind yet. The first holds 10, the next 20...
    pub fn with(names: &[&str]) -> Self {
        let mut sim = Sim::new();
        for (index, name) in names.iter().enumerate() {
            if name.starts_with('C') {
                sim.add_on_c(name, OnC::Folder([10 * (index as u32 + 1)].into()));
                continue;
            }
            let place = SimPlace {
                originals: [10 * (index as u32 + 1)].into(),
                remembered: Content::new(),
                disks: BTreeMap::new(),
                returning: None,
                aside: false,
                view: View::Originals,
                missing: false,
                cannot_attach: false,
                in_use: false,
                unreadable: false,
                system: false,
            };
            sim.places.insert(name.to_string(), place);
        }
        sim
    }

    /// A folder on C: that setup kept outside, holding 50.
    pub fn with_setup_folder(name: &str) -> Self {
        let mut sim = Sim::new();
        sim.setup_folders.push(name.into());
        sim.copies.insert(PlaceId::MAX, ([50].into(), true));
        sim.add_on_c(name, OnC::Copy(PlaceId::MAX));
        sim
    }

    fn add_on_c(&mut self, name: &str, shown: OnC) {
        let layers = self.layers.values_mut().map(|l| &mut l.folders);
        for folders in layers.chain(self.sessions.values_mut().map(|s| &mut s.folders)) {
            let folder = InWindows {
                shown: shown.clone(),
                aside: None,
                returning: None,
            };
            folders.insert(name.into(), folder);
        }
    }

    /// The folders on C: of the running Windows.
    fn on_c(&mut self) -> &mut Folders {
        match self.booted {
            Booted::Original => panic!("the original Windows has its own C:"),
            Booted::Layer(id) => &mut self.layers.get_mut(&id).unwrap().folders,
            Booted::Session(s) => &mut self.sessions.get_mut(&key(s)).unwrap().folders,
        }
    }

    fn folder(&mut self, place: &Place) -> &mut InWindows {
        self.on_c().get_mut(&place.target.to_string()).unwrap()
    }

    /// Everything on any disk that shows this copy.
    fn shows_copy(&self, id: PlaceId) -> bool {
        let layers = self.layers.values().map(|l| &l.folders);
        let mut all = layers.chain(self.sessions.values().map(|s| &s.folders));
        all.any(|folders| folders.values().any(|f| f.shown == OnC::Copy(id)))
    }

    fn copy_id(&self, place: &Place) -> PlaceId {
        if place.link.unwrap().setup {
            assert!(self.setup_folders.contains(&place.target.to_string()));
            return PlaceId::MAX;
        }
        place.id
    }

    fn set_stray_aside(&mut self, place: &Place) -> Result<()> {
        if let OnC::Folder(content) = self.folder(place).shown.clone() {
            self.operation()?;
            self.folder(place).shown = OnC::Nothing;
            self.strays.push(content);
        }
        Ok(())
    }

    fn cut_now(&self) -> bool {
        self.on && self.fuse == Some(0)
    }

    /// Checks that a folder on C: is changed only in the thawed Windows that is being changed.
    fn check_thawed(&self, place: &Place, stage: Stage) {
        assert_eq!(self.saved_stage(place), stage);
        let Booted::Layer(id) = self.booted else {
            panic!("moved a folder in a Windows that is not kept")
        };
        assert_eq!(self.state.mode, Mode::Maintenance(id));
    }

    pub fn place(&mut self, name: &str) -> &mut SimPlace {
        self.places.get_mut(name).unwrap()
    }

    /// Someone saves a file in a drive or folder.
    pub fn write(&mut self, name: &str, change: u32) {
        if name.starts_with('C') {
            match &mut self.on_c().get_mut(name).unwrap().shown {
                OnC::Nothing => panic!("{name} is not there"),
                OnC::Folder(content) => content.insert(change),
                &mut OnC::Copy(id) => self.copies.get_mut(&id).unwrap().0.insert(change),
            };
            return;
        }
        let place = self.place(name);
        match &mut place.view {
            View::Nothing => panic!("{name} is not there"),
            View::Originals => place.originals.insert(change),
            View::Disk(id) => place.disks.get_mut(id).unwrap().content.insert(change),
            View::Throwaway(_, content) => content.insert(change),
        };
    }

    pub fn place_files(&self, name: &str) -> Vec<DiskId> {
        self.places[name].disks.keys().copied().collect()
    }

    pub fn shows_originals(&self, name: &str) -> bool {
        self.places[name].view == View::Originals
    }

    pub fn full_disks(&self) -> usize {
        self.full.len()
    }

    pub fn restarting(&self) -> bool {
        self.rebooting
    }

    fn rest(&mut self) -> Rest {
        let mut places = BTreeMap::new();
        for (name, place) in &self.places {
            let in_rewind = |p: &Place| p.target.to_string() == *name && p.stage.on_disk();
            let in_rewind = self.state.places.iter().any(in_rewind);
            let seen = match &place.view {
                View::Nothing => {
                    assert!(self.expected_problems.contains(name), "{name} is not there");
                    continue;
                }
                View::Originals => {
                    assert!(!in_rewind, "{name} shows its old originals");
                    (true, place.originals.clone())
                }
                View::Disk(id) => (true, place.disks[id].content.clone()),
                View::Throwaway(_, content) => (false, content.clone()),
            };
            assert!(
                !seen.1.contains(&JUNK),
                "{name} still has the files of a customer"
            );
            places.insert(name.clone(), seen);
        }
        let thawed = matches!(self.booted, Booted::Layer(_));
        let original = self.booted == Booted::Original;
        let on_c = if original {
            Folders::new()
        } else {
            self.on_c().clone()
        };
        for (name, folder) in on_c {
            let seen = match folder.shown {
                OnC::Nothing => {
                    assert!(
                        self.expected_problems.contains(&name),
                        "{name} is not there"
                    );
                    continue;
                }
                OnC::Folder(content) => (thawed, content),
                OnC::Copy(id) => {
                    let (content, complete) = &self.copies[&id];
                    assert!(complete, "{name} shows an incomplete copy");
                    (true, content.clone())
                }
            };
            assert!(!seen.1.contains(&JUNK), "{name} was not wiped");
            places.insert(name, seen);
        }
        if !thawed && !original {
            for folder in self.on_c().values_mut() {
                if let OnC::Folder(content) = &mut folder.shown {
                    content.insert(JUNK);
                }
            }
        }
        for place in self.places.values_mut() {
            if let View::Throwaway(_, content) = &mut place.view {
                content.insert(JUNK);
            }
        }
        Rest {
            thawed,
            content: self.content(),
            places,
        }
    }

    /// Drives without a letter in the registry of the running Windows.
    fn hidden(&mut self) -> Option<&mut BTreeSet<char>> {
        match self.booted {
            Booted::Original => None,
            Booted::Layer(id) => Some(&mut self.layers.get_mut(&id).unwrap().hidden),
            Booted::Session(s) => Some(&mut self.sessions.get_mut(&key(s)).unwrap().hidden),
        }
    }

    fn saved_stage(&self, place: &Place) -> Stage {
        self.state
            .place(place.id)
            .expect("place is not saved")
            .stage
    }

    fn at(&mut self, place: &Place) -> Result<&mut SimPlace> {
        let place = self.places.get_mut(&place.target.to_string()).unwrap();
        if place.missing {
            bail!("the disk is not connected");
        }
        Ok(place)
    }

    /// `partly` is what is done when the power goes in the middle.
    fn long_operation(&mut self, place: &Place, partly: impl FnOnce(&mut SimPlace)) -> Result<()> {
        if self.on
            && self.fuse == Some(0)
            && let Ok(place) = self.at(place)
        {
            partly(place);
        }
        self.operation()
    }

    fn hide(&mut self, place: &Place) -> Result<()> {
        let sim = self.at(place)?;
        if sim.view == View::Originals {
            sim.view = View::Nothing;
        }
        match place.target {
            Target::Drive(letter) => {
                let hidden = self.hidden().expect("hid a drive in the original Windows");
                hidden.insert(letter);
            }
            Target::Folder(_) => sim.aside = true,
        }
        Ok(())
    }

    fn unhide(&mut self, place: &Place) -> Result<()> {
        let sim = self.at(place)?;
        assert!(
            sim.open_disks().is_empty(),
            "showed originals over an open disk"
        );
        assert!(!sim.aside, "showed an original folder that is moved aside");
        sim.view = View::Originals;
        if let (Target::Drive(letter), Some(hidden)) = (&place.target, self.hidden()) {
            hidden.remove(letter);
        }
        Ok(())
    }

    fn open_disk(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        self.operation()?;
        assert!(
            self.saved_stage(place).on_disk(),
            "the state still says that originals are used"
        );
        let saved = self.state.place(place.id).unwrap();
        assert!(
            saved.disks.iter().any(|d| d.id == disk),
            "disk {disk} is not saved yet"
        );
        self.hide(place)?;
        if let Target::Folder(path) = &place.target
            && let Some(drive) = self.places.get(&path[..2])
        {
            assert!(
                drive.view != View::Nothing,
                "{path} was started before its drive"
            );
        }
        let sim = self.at(place)?;
        if sim.cannot_attach {
            bail!("the virtual disk is damaged");
        }
        assert_eq!(sim.view, View::Nothing, "attached twice");
        sim.check(disk);
        Ok(())
    }
}

impl SimPlace {
    fn check(&self, mut id: DiskId) {
        loop {
            let disk = self
                .disks
                .get(&id)
                .unwrap_or_else(|| panic!("disk {id} is gone"));
            assert!(disk.complete, "disk {id} is incomplete");
            let Some((parent, version)) = disk.parent else {
                return;
            };
            assert_eq!(
                self.disks[&parent].version, version,
                "disk {parent} changed under {id}"
            );
            id = parent;
        }
    }

    fn open_disks(&self) -> Vec<DiskId> {
        let (View::Disk(id) | View::Throwaway(id, _)) = self.view else {
            return vec![];
        };
        std::iter::successors(Some(id), |id| Some(self.disks[id].parent?.0)).collect()
    }

    fn base(content: Content, complete: bool) -> BTreeMap<DiskId, PlaceFile> {
        [(
            0,
            PlaceFile {
                parent: None,
                version: 0,
                content,
                complete,
            },
        )]
        .into()
    }
}

/// The path to its parent that Windows stores in a new child disk.
fn stored_parent(child: &Path, parent: &Path) -> String {
    let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_string();
    let (from, to) = (child.parent().unwrap(), parent.parent().unwrap());
    if from == to {
        return format!(r".\{}", name(parent));
    }
    format!(r"..\{}\{}", name(to), name(parent))
}

impl Sim {
    /// The boot manager finds a parent only in the folder of its child. `child` was copied from the
    /// template of its parent, so it has the path that was right for the template.
    fn check_folders(&self, child: &Path, parent: LayerId) {
        let paths = Paths::new("Rewind");
        let stored = stored_parent(&paths.template(parent), &paths.layer(parent));
        let found = parent_beside(&stored).map(|name| child.with_file_name(name));
        assert_eq!(found, Some(paths.layer(parent)), "{child:?} does not boot");
        if let Some(next) = self.layers[&parent].parent {
            self.check_folders(&paths.layer(parent), next.layer);
        }
    }

    fn check_link(&self, link: Link, what: &str) {
        let layer = self
            .layers
            .get(&link.layer)
            .unwrap_or_else(|| panic!("{what}: layer {} is gone", link.layer));
        assert_eq!(
            layer.version, link.version,
            "{what}: layer {} was written after its child was made",
            link.layer
        );
        if let Some(parent) = layer.parent {
            self.check_link(parent, what);
        }
    }

    fn check_bootable(&self, target: BootTarget) {
        let paths = Paths::new("Rewind");
        match target {
            BootTarget::Original => {}
            BootTarget::Session(s) => {
                let link = self.sessions[&key(s)].link;
                self.check_link(link, "session");
                self.check_folders(&paths.session(s), link.layer);
            }
            BootTarget::Layer(id) => {
                assert_eq!(
                    self.maintenance_entry,
                    Some(id),
                    "the maintenance entry points elsewhere"
                );
                let disk = self
                    .layers
                    .get(&id)
                    .unwrap_or_else(|| panic!("layer {id} is gone"));
                if let Some(parent) = disk.parent {
                    self.check_link(parent, "layer");
                    self.check_folders(&paths.layer(id), parent.layer);
                }
                assert!(
                    !self.has_children(id),
                    "starting layer {id} would write under its children"
                );
            }
        }
    }

    fn has_children(&self, id: LayerId) -> bool {
        self.templates.contains_key(&id)
            || self.small.contains_key(&id)
            || self.sessions.values().any(|s| s.link.layer == id)
            || self
                .layers
                .values()
                .any(|l| l.parent.is_some_and(|p| p.layer == id))
    }

    fn chain(&self, mut id: LayerId) -> Vec<LayerId> {
        let mut chain = vec![id];
        while let Some(parent) = self.layers[&id].parent {
            id = parent.layer;
            chain.push(id);
        }
        chain
    }

    /// Layers opened by the running Windows.
    fn open_layers(&self) -> Vec<LayerId> {
        match self.booted {
            Booted::Original => vec![],
            Booted::Layer(id) => self.chain(id),
            Booted::Session(s) => self.chain(self.sessions[&key(s)].link.layer),
        }
    }

    pub fn content(&self) -> Content {
        self.open_layers()
            .iter()
            .flat_map(|id| self.layers[id].changes.clone())
            .collect()
    }

    pub fn layer_files(&self) -> Vec<LayerId> {
        self.layers.keys().copied().collect()
    }

    fn power_on(&mut self, target: BootTarget) {
        if self.on && (self.rebooting || !self.plug_pulled) {
            self.full.retain(|disk| *disk != self.booted);
        }
        (self.on, self.rebooting) = (true, false);
        self.service = Service::Working;
        self.clean_start = true;
        self.booted = match target {
            BootTarget::Original => Booted::Original,
            BootTarget::Layer(id) => {
                self.layers.get_mut(&id).unwrap().version += 1;
                Booted::Layer(id)
            }
            BootTarget::Session(s) => {
                let disk = &self.sessions[&key(s)];
                assert!(
                    disk.used || !disk.dirty,
                    "a changed session started without its used mark"
                );
                self.clean_start = !disk.dirty;
                Booted::Session(s)
            }
        };
        self.started.push(self.booted);
        if self.booted != Booted::Original && !self.full.contains(&self.booted) {
            self.full.push(self.booted);
        }
        assert!(
            self.at_most_two_full(),
            "no space for {:?}, {:?}",
            self.full,
            self.state
        );
        if self.early_program && self.booted != Booted::Original {
            for folder in self.on_c().values_mut() {
                if folder.shown == OnC::Nothing {
                    folder.shown = OnC::Folder([STRAY].into());
                }
            }
        }
        let hidden = self.hidden().cloned().unwrap_or_default();
        for (name, place) in &mut self.places {
            let no_letter = hidden.iter().any(|letter| *name == format!("{letter}:"));
            let gone = place.missing || place.aside || no_letter;
            place.view = if gone { View::Nothing } else { View::Originals };
        }
    }

    fn at_most_two_full(&self) -> bool {
        // Accepted: a cut after discard, another in the session after it, and a third at its automatic
        // restart. The dropped layer cannot be deleted before that restart.
        let kept = self.state.chain(self.state.layer());
        let dropped = |disk: &Booted| matches!(disk, Booted::Layer(id) if !kept.contains(id));
        let full = self.full.iter();
        full.filter(|disk| self.state.used_boots == 0 || !dropped(disk))
            .count()
            <= 2
    }

    fn has_room_for(&self, target: BootTarget) -> bool {
        let mut sim = self.clone();
        let next = match target {
            BootTarget::Original => return true,
            BootTarget::Layer(id) => Booted::Layer(id),
            BootTarget::Session(s) => Booted::Session(s),
        };
        // As in `power_on`.
        if sim.on && (sim.rebooting || !sim.plug_pulled) {
            sim.full.retain(|disk| *disk != sim.booted);
        }
        if !sim.full.contains(&next) {
            sim.full.push(next);
        }
        sim.at_most_two_full()
    }

    /// Starts from the default until no automatic restart follows. `None` if the power was cut.
    pub fn start(&mut self) -> Option<Rest> {
        for _ in 0..=8 {
            let target = self.next_start();
            self.check_bootable(target);
            if self.has_menu && !self.has_room_for(target) {
                // Somebody chose different lines after two cuts, which leaves three full disks. That
                // start fails, and the owner has to repair.
                let always_the_same = [0, !0].contains(&self.choices);
                assert!(
                    !always_the_same,
                    "no room to start {target:?}: {:?}",
                    self.full
                );
                self.start_from_menu(BootTarget::Original);
                if engine::repair(self, false).is_err() {
                    assert!(!self.on, "the repair failed");
                    return None;
                }
                continue;
            }
            self.power_on(target);
            let result = engine::on_boot(self);
            if !self.on {
                return None;
            }
            let outcome = result.expect("on_boot failed");
            assert_eq!(outcome.will_restart, self.rebooting);
            self.service = match outcome.will_restart {
                true => Service::Restarting,
                false => Service::Done,
            };
            self.check_shown_state();
            if !self.rebooting {
                let (message, expected) = (&outcome.message, &self.expected_problems);
                assert_eq!(outcome.ok, expected.is_empty(), "{message}");
                assert!(
                    expected.iter().all(|name| message.contains(name)),
                    "{message}"
                );
                assert!(self.clean_start, "came to rest in a used session");
                if matches!(self.booted, Booted::Session(_)) && !self.stuck_default {
                    let shown = engine::protection(&self.state, self.booted, self.service);
                    assert_eq!(shown, (Protection::Frozen, None));
                }
                self.touch();
                let full = &self.full;
                let others = full.iter().any(|disk| *disk != self.booted);
                assert!(!others, "still full: {full:?} in {:?}", self.booted);
                let rest = self.rest();
                if self.worker {
                    let worked = engine::finish_work(self);
                    if !self.on {
                        return None;
                    }
                    worked.expect("work failed");
                }
                return Some(rest);
            }
        }
        panic!("automatic reboot loop");
    }

    /// A start in which Rewind can neither lock in the layer nor go back to it. The service tries
    /// 7 times. False if the power was cut.
    pub fn start_without_way_back(&mut self) -> bool {
        assert!(matches!(self.state.mode, Mode::Commit(_)));
        loop {
            let target = self.next_start();
            self.check_bootable(target);
            self.power_on(target);
            let closing = match self.booted {
                Booted::Session(_) if state::may_close(&self.state) => {
                    !self.closed_cleanly(self.state.layer()).unwrap()
                }
                booted => matches!(booted, Booted::Layer(_)),
            };
            if !closing {
                break;
            }
            let result = engine::on_boot(self);
            if !self.on {
                return false;
            }
            assert!(result.unwrap().will_restart);
        }
        let (state, default) = (self.state.clone(), self.default);
        assert!(matches!(default, BootTarget::Session(_)), "{default:?}");
        for _ in 0..7 {
            let result = engine::on_boot(self);
            assert_eq!((&self.state, self.default), (&state, default));
            assert!(!self.rebooting);
            if !self.on {
                return false;
            }
            check_no_way_back(&result.unwrap_err());
        }
        self.touch();
        true
    }

    fn next_start(&mut self) -> BootTarget {
        if let Some(once) = self.once.take() {
            return once;
        }
        match self.menu.first() {
            Some(first) if *first != self.default => {
                let choose_first = self.choices & 1 == 1;
                self.choices = self.choices.rotate_right(1);
                if choose_first { *first } else { self.default }
            }
            _ => self.default,
        }
    }

    fn as_known_here(&self, state: &State) -> State {
        let mut state = state.clone();
        let old = match self.booted {
            Booted::Session(_) => self.old_sessions,
            Booted::Layer(_) => self.old_layers,
            Booted::Original => false,
        };
        if old {
            state.close_tries = 0;
        }
        state
    }

    pub fn pull_the_plug(&mut self) {
        self.on = false;
    }

    /// The next start fails, or Windows Update uses it for itself.
    pub fn lose_one_time_start(&mut self) {
        self.once = None;
    }

    /// As setup leaves it once the menu is in use.
    pub fn with_menu(mut self, choices: u32) -> Self {
        (self.has_menu, self.choices) = (true, choices);
        self.once = Some(self.default);
        self.menu = vec![self.default, BootTarget::Original];
        self
    }

    /// What Windows Update can make of the default and the menu. Somebody then chooses the Windows
    /// for customers, which is always one of the lines.
    pub fn changed_by_windows(&self) -> Vec<Sim> {
        let ours = *(self.menu.iter())
            .find(|line| **line != BootTarget::Original)
            .unwrap();
        let mut changed = vec![];
        for default in [BootTarget::Original, ours, self.default] {
            for menu in [[ours, BootTarget::Original], [BootTarget::Original, ours]] {
                let mut sim = self.clone();
                (sim.default, sim.menu, sim.once) = (default, menu.into(), Some(ours));
                changed.push(sim);
            }
        }
        changed
    }

    /// Whatever the boot manager can start has to be there, and must not be a locked layer.
    fn check_boot_store(&self) {
        if self.has_menu && !self.started_locked {
            for target in self.menu.iter().chain(&self.once).chain([&self.default]) {
                self.check_bootable(*target);
            }
        }
    }

    /// FROZEN promises that this session goes on and that the next clean one is there.
    fn check_shown_state(&self) {
        let Booted::Session(running) = self.booted else {
            return;
        };
        let (shown, _) = engine::protection(&self.state, self.booted, self.service);
        if shown == Protection::Frozen {
            assert_eq!(self.service, Service::Done, "FROZEN too early");
            let next = &self.sessions[&key(self.state.fresh)];
            let clean = running != self.state.fresh && !next.used && !next.dirty;
            let layer = self.state.layer();
            assert!(clean && next.link.layer == layer, "FROZEN, but not ready");
        }
        if self.service == Service::Restarting {
            assert_eq!(shown, Protection::Finishing);
        }
    }

    /// While the PC is in use, the next start shows no menu and is not a used session.
    fn check_next_start(&self, context: &str) {
        if !self.has_menu || self.stuck_default {
            return;
        }
        let next = self.default;
        assert_eq!((self.once, self.menu[0]), (Some(next), next), "{context}");
        if let BootTarget::Session(s) = next {
            assert!(
                !self.sessions[&key(s)].used,
                "{context}: starts a used session"
            );
        }
    }

    /// The plain template and the small one.
    pub fn has_templates(&self, layer: LayerId) -> (bool, bool) {
        let has = |templates: &BTreeMap<_, _>| templates.contains_key(&layer);
        (has(&self.templates), has(&self.small))
    }

    pub fn lose_session(&mut self, session: Session) {
        self.sessions.remove(&key(session));
    }

    pub fn starts_original(&self) -> bool {
        self.default == BootTarget::Original
    }

    pub fn start_from_menu(&mut self, target: BootTarget) {
        self.once = None;
        self.started_locked |= matches!(target, BootTarget::Layer(id) if self.has_children(id));
        self.power_on(target);
    }

    /// What `rewind menu` starts by itself, or `None` if it refuses. The same as `check_menu` in
    /// crates/rewind/src/checks.rs.
    pub fn menu_starts(&self) -> Option<BootTarget> {
        let state = &self.state;
        match (state.mode, self.booted) {
            (Mode::Maintenance(n), Booted::Session(_)) => Some(BootTarget::Layer(n)),
            (Mode::Maintenance(n), Booted::Layer(id)) if id == n => Some(BootTarget::Layer(n)),
            (Mode::Frozen(n), Booted::Session(s))
                if s != state.fresh
                    && state.session_layer == n
                    // A dropped layer can still have its full size. With the running session and the
                    // next one, that would be three.
                    && state.layers.len() == state.chain(n).len() =>
            {
                Some(BootTarget::Session(state.fresh))
            }
            _ => None,
        }
    }

    /// `rewind menu`. It is not in the engine, because it changes only the boot store.
    pub fn restart_into_menu(&mut self) -> Result<()> {
        let next = self.menu_starts().expect("refused");
        self.set_default(next)?;
        self.operation()?;
        self.once = None;
        self.reboot()
    }

    /// Whether the next start shows the menu, and what starts if nobody chooses.
    pub fn next_without_a_choice(&self) -> (bool, BootTarget) {
        if let Some(once) = self.once {
            return (false, once);
        }
        let default = self.default;
        assert_eq!(self.menu, [default, BootTarget::Original]);
        (true, default)
    }

    /// The boot rules stopped with an error where the power would have gone. Windows goes on.
    pub fn service_failed(&self) -> Sim {
        let mut sim = self.clone();
        (sim.on, sim.service) = (true, Service::Working);
        sim
    }

    /// Runs an owner command. False if the power was cut before it finished.
    pub fn command(&mut self, command: Command, restart: bool) -> bool {
        let result = command(self, restart);
        if !self.on {
            return false;
        }
        let outcome = result.expect("command failed");
        assert!(outcome.ok, "{}", outcome.message);
        assert_eq!(outcome.will_restart, self.rebooting);
        assert!(
            restart || !self.rebooting,
            "restarted without being asked to"
        );
        true
    }

    /// The owner installs something in the running layer.
    pub fn install(&mut self, change: u32) {
        let Booted::Layer(id) = self.booted else {
            panic!("not thawed")
        };
        self.layers.get_mut(&id).unwrap().changes.insert(change);
    }

    /// Anything running in a session changes it.
    fn touch(&mut self) {
        if let Booted::Session(s) = self.booted {
            self.sessions.get_mut(&key(s)).unwrap().dirty = true;
        }
    }

    /// Equal for equal PCs, whatever happened before.
    pub fn fingerprint(&self) -> Fingerprint {
        struct Hash(DefaultHasher, DefaultHasher);
        impl std::fmt::Write for Hash {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                self.0.write(text.as_bytes());
                self.1.write(text.as_bytes());
                Ok(())
            }
        }
        let mut sim = self.clone();
        (sim.fuse, sim.ops, sim.cuts) = (None, 0, None);
        sim.started.clear();
        let mut hash = Hash(DefaultHasher::new(), DefaultHasher::new());
        hash.1.write_u8(1);
        write!(hash, "{sim:?}").unwrap();
        (hash.0.finish(), hash.1.finish())
    }

    fn operation(&mut self) -> Result<()> {
        if let Some(mut cuts) = self.cuts.take() {
            if self.on {
                let mut cut = self.clone();
                (cut.on, cut.fuse) = (false, None);
                cuts.push(cut);
            }
            self.cuts = Some(cuts);
        }
        if self.fuse == Some(0) {
            self.on = false;
        }
        if !self.on {
            bail!("no power");
        }
        assert!(
            !self.rebooting,
            "an operation after the reboot was requested"
        );
        self.check_boot_store();
        self.check_shown_state();
        self.fuse = self.fuse.map(|left| left - 1);
        self.ops += 1;
        self.touch();
        Ok(())
    }
}

impl Platform for Sim {
    fn booted(&self) -> Result<Booted> {
        Ok(self.booted)
    }
    fn load_state(&self) -> Result<State> {
        Ok(self.as_known_here(&self.state))
    }
    fn save_state(&mut self, state: &State) -> Result<()> {
        self.operation()?;
        self.state = self.as_known_here(state);
        Ok(())
    }
    fn session_used(&self) -> Result<bool> {
        let Booted::Session(s) = self.booted else {
            panic!("session_used outside a session")
        };
        Ok(self.sessions[&key(s)].used)
    }
    fn mark_session_used(&mut self) -> Result<()> {
        self.operation()?;
        let Booted::Session(s) = self.booted else {
            panic!("marked outside a session")
        };
        self.sessions.get_mut(&key(s)).unwrap().used = true;
        Ok(())
    }
    fn refresh_session(&mut self, session: Session, layer: LayerId) -> Result<()> {
        self.operation()?;
        if self.refresh_fails {
            bail!("the disk is full");
        }
        assert_ne!(
            self.booted,
            Booted::Session(session),
            "refreshed the running session"
        );
        let link = *self
            .small
            .get(&layer)
            .unwrap_or_else(|| panic!("no template {layer}"));
        self.check_link(link, "template");
        let hidden = self.layers[&layer].hidden.clone();
        let folders = self.layers[&layer].folders.clone();
        self.full.retain(|disk| *disk != Booted::Session(session));
        self.sessions.insert(
            key(session),
            SessionDisk {
                link,
                dirty: false,
                used: false,
                hidden,
                folders,
            },
        );
        Ok(())
    }
    fn create_template(&mut self, layer: LayerId) -> Result<()> {
        self.operation()?;
        assert!(
            !self.open_layers().contains(&layer),
            "template of open layer {layer}"
        );
        let again = self.has_children(layer);
        let version = self.layers[&layer].version;
        self.templates.insert(layer, Link { layer, version });
        // This part can take minutes, and only here it turns out that the layer is damaged.
        self.operation()?;
        if self.cannot_lock {
            bail!(CannotLock(
                "There are errors in its files. Make 90 GB of room.".into()
            ));
        }
        self.small.insert(layer, Link { layer, version });
        if self.full.contains(&Booted::Layer(layer)) {
            // Repair does not start it once more, and a cut there can leave the template.
            let tried = !state::may_close(&self.as_known_here(&self.state))
                || self.booted == Booted::Original
                || again;
            assert!(
                tried || matches!(self.closed_cleanly, Answer::Yes | Answer::Error),
                "locked in layer {layer} at its full size at once"
            );
            // There is still room for two more, but every thaw and freeze needs it too.
            self.full.retain(|disk| *disk != Booted::Layer(layer));
            self.locked_large.insert(layer);
        }
        Ok(())
    }
    fn closed_cleanly(&self, layer: LayerId) -> Result<bool> {
        assert!(matches!(self.booted, Booted::Session(_)));
        assert_eq!(self.state.mode, Mode::Commit(layer));
        let closed = match self.closed_cleanly {
            Answer::Right => !self.full.contains(&Booted::Layer(layer)),
            Answer::Yes => true,
            Answer::No => false,
            Answer::Error => bail!("cannot read the file"),
        };
        Ok(closed || self.has_children(layer))
    }
    fn unlock_layer(&mut self, layer: LayerId) -> Result<()> {
        self.operation()?;
        self.templates.remove(&layer);
        self.small.remove(&layer);
        assert!(
            !self.has_children(layer),
            "unlocked layer {layer} under its children"
        );
        if self.no_room {
            bail!("There is no room to go back. Make 40 GB of room.");
        }
        Ok(())
    }
    fn create_layer(&mut self, layer: LayerId, parent: LayerId) -> Result<()> {
        self.operation()?;
        assert!(
            !self.layers.contains_key(&layer),
            "layer {layer} already exists"
        );
        let link = *self
            .templates
            .get(&parent)
            .unwrap_or_else(|| panic!("no template {parent}"));
        self.check_link(link, "template");
        let hidden = self.layers[&parent].hidden.clone();
        let folders = self.layers[&parent].folders.clone();
        self.layers.insert(
            layer,
            LayerDisk {
                parent: Some(link),
                version: 0,
                changes: Content::new(),
                hidden,
                folders,
            },
        );
        self.maintenance_entry = Some(layer);
        Ok(())
    }
    fn delete_layer(&mut self, layer: LayerId) -> Result<()> {
        self.operation()?;
        assert!(
            !self.open_layers().contains(&layer),
            "deleted open layer {layer}"
        );
        self.templates.remove(&layer);
        self.small.remove(&layer);
        self.full.retain(|disk| *disk != Booted::Layer(layer));
        assert!(
            !self.has_children(layer),
            "deleted layer {layer} under its children"
        );
        assert_ne!(
            self.default,
            BootTarget::Layer(layer),
            "deleted the default"
        );
        self.layers.remove(&layer);
        Ok(())
    }
    fn set_default(&mut self, target: BootTarget) -> Result<()> {
        self.operation()?;
        if let BootTarget::Session(s) = target
            && !self.sessions.contains_key(&key(s))
        {
            bail!("session {s:?} is missing");
        }
        self.check_bootable(target);
        let saved_first = match target {
            BootTarget::Session(s) => {
                let known = self.state.fresh == s || self.booted == Booted::Session(s);
                known && !matches!(self.state.mode, Mode::Maintenance(_))
            }
            // While it is locked in, only to close it once more.
            BootTarget::Layer(id) => {
                let closing = self.state.mode == Mode::Commit(id)
                    && self.state.used_boots == 1
                    && (self.state.close_tries > 0 || self.old_sessions);
                self.state.mode == Mode::Maintenance(id) || closing
            }
            BootTarget::Original => true,
        };
        assert!(
            saved_first,
            "default {target:?} does not match the saved {:?}",
            self.state
        );
        if self.stuck_default {
            return Ok(());
        }
        if self.has_menu {
            self.once = None;
            self.operation()?;
            self.menu = vec![target];
            if target != BootTarget::Original {
                self.menu.push(BootTarget::Original);
            }
            self.operation()?;
        }
        self.default = target;
        if self.has_menu {
            self.operation()?;
            self.once = Some(target);
        }
        Ok(())
    }
    fn reboot(&mut self) -> Result<()> {
        self.operation()?;
        self.rebooting = true;
        Ok(())
    }

    fn drive_facts(&self, letter: char) -> Result<DriveFacts> {
        Ok(DriveFacts {
            letter,
            label: "Data".into(),
            volume: format!("volume of {letter}"),
            size_bytes: 1000 * GB,
            free_bytes: 600 * GB,
            rewind_bytes: 0,
            fixed: true,
            ntfs: true,
            bitlocker: false,
            system: self
                .places
                .get(&format!("{letter}:"))
                .is_some_and(|p| p.system),
            other_reason: None,
        })
    }
    fn folder_facts(&self, path: &str) -> Result<FolderFacts> {
        if path.starts_with('C') {
            let Booted::Layer(id) = self.booted else {
                panic!("measured a folder on C: outside the thawed Windows")
            };
            let folder = &self.layers[&id].folders[path];
            let OnC::Folder(content) = &folder.shown else {
                bail!("a link is in the path")
            };
            return Ok(FolderFacts {
                path: path.into(),
                volume: "volume of Rewind".into(),
                size_bytes: content.len() as u64 * GB,
                free_bytes: 500 * GB,
                other_reason: None,
            });
        }
        Ok(FolderFacts {
            path: path.into(),
            volume: format!("volume of {path}"),
            size_bytes: self.places[path].originals.len() as u64 * GB,
            free_bytes: 500 * GB,
            other_reason: None,
        })
    }
    fn place_facts(&self, place: &Place) -> Result<PlaceFacts> {
        if place.link.is_some() {
            let id = self.copy_id(place);
            let folders = match self.booted {
                Booted::Original => None,
                Booted::Layer(id) => Some(&self.layers[&id].folders),
                Booted::Session(s) => Some(&self.sessions[&key(s)].folders),
            };
            let folder = folders.map(|f| &f[&place.target.to_string()]);
            let shown = folder.is_some_and(|f| f.shown == OnC::Copy(id));
            let in_place = |f: &InWindows| f.shown != OnC::Nothing && f.aside.is_none();
            return Ok(PlaceFacts {
                found: shown || folder.is_some_and(in_place),
                attached: shown && self.copies.contains_key(&id),
                free_bytes: 500 * GB,
            });
        }
        let place = &self.places[&place.target.to_string()];
        Ok(PlaceFacts {
            found: !place.missing,
            attached: !place.open_disks().is_empty(),
            free_bytes: 500 * GB,
        })
    }

    fn attach(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        self.open_disk(place, disk)?;
        let sim = self.at(place)?;
        sim.disks.get_mut(&disk).unwrap().version += 1;
        sim.view = View::Disk(disk);
        Ok(())
    }
    fn attach_throwaway(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        self.open_disk(place, disk)?;
        let sim = self.at(place)?;
        sim.view = View::Throwaway(disk, sim.disks[&disk].content.clone());
        Ok(())
    }
    fn hide_originals(&mut self, place: &Place) -> Result<()> {
        self.operation()?;
        assert!(
            self.saved_stage(place).on_disk(),
            "hid originals that are in use"
        );
        self.hide(place)
    }
    fn create_place_disk(&mut self, place: &Place, disk: DiskId, parent: DiskId) -> Result<()> {
        self.operation()?;
        let sim = self.at(place)?;
        assert!(sim.open_disks().is_empty(), "made a child of an open disk");
        if sim.cannot_attach {
            bail!("the virtual disk is damaged");
        }
        sim.check(parent);
        let (version, content) = (
            sim.disks[&parent].version,
            sim.disks[&parent].content.clone(),
        );
        let parent = Some((parent, version));
        sim.disks.insert(
            disk,
            PlaceFile {
                parent,
                version: 0,
                content,
                complete: true,
            },
        );
        Ok(())
    }
    fn delete_place_disk(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        self.operation()?;
        let sim = self.at(place)?;
        assert!(
            !sim.open_disks().contains(&disk),
            "deleted open disk {disk}"
        );
        sim.disks.remove(&disk);
        Ok(())
    }

    fn copy_in(&mut self, place: &Place) -> Result<u64> {
        if place.link.is_some() {
            assert!(!self.shows_copy(place.id), "copied over a copy in use");
            let OnC::Folder(content) = self.folder(place).shown.clone() else {
                panic!("copied something else than a folder")
            };
            if self.cut_now() {
                self.copies.insert(place.id, (half(&content), false));
            }
            self.operation()?;
            self.check_thawed(place, Stage::Copying);
            if self.c_unreadable {
                bail!("a file is encrypted");
            }
            let size = content.len() as u64 * GB;
            self.copies.insert(place.id, (content, true));
            return Ok(size);
        }
        self.long_operation(place, |sim| {
            sim.disks = SimPlace::base(half(&sim.originals), false)
        })?;
        assert_eq!(self.saved_stage(place), Stage::Copying);
        let sim = self.at(place)?;
        assert_eq!(sim.view, View::Originals);
        if sim.unreadable {
            bail!("a file is encrypted");
        }
        sim.disks = SimPlace::base(sim.originals.clone(), true);
        Ok(sim.originals.len() as u64 * GB)
    }
    fn catch_up(&mut self, place: &Place) -> Result<()> {
        if self.on && self.fuse == Some(0) && matches!(place.target, Target::Drive(_)) {
            let _ = self.hide(place);
        }
        self.long_operation(place, |sim| {
            sim.disks = SimPlace::base(half(&sim.originals), false)
        })?;
        assert_eq!(self.saved_stage(place), Stage::Copied);
        let sim = self.at(place)?;
        if sim.in_use {
            bail!("a file is in use");
        }
        sim.remembered = sim.originals.clone();
        sim.disks = SimPlace::base(sim.originals.clone(), true);
        Ok(())
    }
    fn show_originals(&mut self, place: &Place) -> Result<()> {
        self.operation()?;
        assert!(!self.saved_stage(place).on_disk());
        self.unhide(place)
    }
    fn delete_originals(&mut self, place: &Place) -> Result<u64> {
        if let Some(link) = place.link {
            assert!(!link.setup, "deleted a folder of the original Windows");
            assert!(!self.shows_copy(place.id), "deleted a copy that is needed");
            if self.cut_now()
                && let Some((content, complete)) = self.copies.get_mut(&place.id)
            {
                (*content, *complete) = (half(content), false);
            }
            self.operation()?;
            assert_eq!(self.saved_stage(place), Stage::Cleaning, "not confirmed");
            if self.c_in_use {
                bail!("a file is in use");
            }
            self.copies.remove(&place.id);
            return Ok(0);
        }
        self.long_operation(place, |sim| {
            let half = half(&sim.remembered);
            sim.originals.retain(|file| !half.contains(file));
        })?;
        assert_eq!(
            self.saved_stage(place),
            Stage::Cleaning,
            "the owner did not confirm"
        );
        let sim = self.at(place)?;
        assert!(
            !sim.open_disks().is_empty(),
            "deleted originals of a disk that is not open"
        );
        sim.originals.retain(|file| !sim.remembered.contains(file));
        Ok(sim.originals.len() as u64)
    }

    fn check_copy_out(&self, _: &Place, _: DiskId) -> Result<()> {
        Ok(())
    }
    fn copy_out(&mut self, place: &Place, disk: DiskId) -> Result<u64> {
        if place.link.is_some() {
            let content = self.copies[&self.copy_id(place)].0.clone();
            if self.cut_now() {
                self.folder(place).returning = Some((half(&content), false));
            }
            self.operation()?;
            self.check_thawed(place, Stage::CopyingOut);
            if self.c_unreadable {
                self.folder(place).returning = Some((half(&content), false));
                bail!("the disk is full");
            }
            let size = content.len() as u64 * GB;
            self.folder(place).returning = Some((content, true));
            return Ok(size);
        }
        self.long_operation(place, |sim| {
            sim.returning = Some((half(&sim.disks[&disk].content), false))
        })?;
        assert!(self.saved_stage(place).on_disk());
        let sim = self.at(place)?;
        sim.check(disk);
        sim.returning = Some((sim.disks[&disk].content.clone(), true));
        Ok(sim.disks[&disk].content.len() as u64 * GB)
    }
    fn catch_up_out(&mut self, place: &Place, disk: DiskId) -> Result<()> {
        assert_eq!(self.saved_stage(place), Stage::CopiedOut);
        assert!(
            self.at(place)?.open_disks().is_empty(),
            "the disk can still change"
        );
        self.copy_out(place, disk).map(drop)
    }
    fn put_back(&mut self, place: &Place) -> Result<()> {
        self.long_operation(place, |sim| {
            if let Some((files, _)) = &sim.returning {
                sim.originals.extend(half(files));
            }
        })?;
        assert_eq!(self.saved_stage(place), Stage::Returned);
        let sim = self.at(place)?;
        if let Some((files, complete)) = sim.returning.take() {
            assert!(complete, "put back an incomplete copy");
            sim.originals.retain(|file| !sim.remembered.contains(file));
            sim.originals.extend(files);
        }
        sim.aside = false;
        self.unhide(place)
    }
    fn delete_place_files(&mut self, place: &Place) -> Result<()> {
        if let Some(link) = place.link {
            assert!(!link.setup && !self.shows_copy(place.id));
            if self.cut_now()
                && let Some((content, complete)) = self.copies.get_mut(&place.id)
            {
                (*content, *complete) = (half(content), false);
            }
            self.operation()?;
            assert_eq!(self.saved_stage(place), Stage::Returned);
            self.copies.remove(&place.id);
            return Ok(());
        }
        self.long_operation(place, |sim| drop(sim.disks.remove(&0)))?;
        assert_eq!(
            self.saved_stage(place),
            Stage::Returned,
            "deleted disks that still count"
        );
        let sim = self.at(place)?;
        assert!(
            sim.returning.is_none() && !sim.aside,
            "deleted files that were not put back"
        );
        sim.disks.clear();
        Ok(())
    }

    fn setup_folders(&self) -> Result<Option<Vec<String>>> {
        Ok((!self.c_is_fixed).then(|| self.setup_folders.clone()))
    }
    fn link(&mut self, place: &Place) -> Result<()> {
        self.check_thawed(place, Stage::Moved);
        let id = place.id;
        if self.folder(place).aside.is_some() {
            self.set_stray_aside(place)?;
        }
        if let OnC::Folder(content) = self.folder(place).shown.clone() {
            if self.cut_now() {
                self.copies.insert(id, (half(&content), false));
            }
            self.operation()?;
            if self.c_in_use {
                bail!("a file is in use");
            }
            self.copies.insert(id, (content.clone(), true));
            self.operation()?;
            let folder = self.folder(place);
            (folder.shown, folder.aside) = (OnC::Nothing, Some(content));
        }
        if self.c_undo_fails {
            bail!("the folder could not be put back");
        }
        self.operation()?;
        assert!(self.copies[&id].1, "linked to an incomplete copy");
        let folder = self.folder(place);
        if folder.shown == OnC::Nothing {
            folder.shown = OnC::Copy(id);
        }
        assert_eq!(folder.shown, OnC::Copy(id));
        self.operation()?;
        self.folder(place).aside = None;
        Ok(())
    }
    fn unlink(&mut self, place: &Place) -> Result<()> {
        self.check_thawed(place, Stage::CopiedOut);
        let id = self.copy_id(place);
        let content = self.copies[&id].0.clone();
        if self.folder(place).shown == OnC::Copy(id) {
            if self.cut_now() {
                self.folder(place).returning = Some((half(&content), false));
            }
            self.operation()?;
            if self.c_in_use {
                bail!("a file is in use");
            }
            self.folder(place).returning = Some((content, true));
            self.operation()?;
            self.folder(place).shown = OnC::Nothing;
        } else if self.folder(place).returning.is_some() {
            self.set_stray_aside(place)?;
        }
        if self.c_undo_fails {
            bail!("the link could not be put back");
        }
        self.operation()?;
        let folder = self.folder(place);
        if folder.shown == OnC::Nothing {
            let (content, complete) = folder.returning.take().unwrap();
            assert!(complete, "put back an incomplete copy");
            folder.shown = OnC::Folder(content);
        }
        Ok(())
    }
    fn cancel_copy_out(&mut self, place: &Place) -> Result<()> {
        self.operation()?;
        assert_eq!(self.saved_stage(place), Stage::CopyingOut);
        self.folder(place).returning = None;
        Ok(())
    }
    fn keep_copy(&mut self, place: &Place) -> Result<String> {
        self.operation()?;
        assert!(!place.link.unwrap().setup);
        if let Some((content, complete)) = self.copies.remove(&place.id) {
            assert!(complete, "kept an incomplete copy");
            self.kept.insert(place.id, content);
        }
        assert!(self.kept.contains_key(&place.id));
        Ok(format!(r"C:\Files kept by Rewind\{} folder", place.id))
    }
}

/// One command (or none) and everything after it, up to the second time a person can use the PC.
pub fn timeline(sim: &mut Sim, command: Option<(Command, bool)>) -> Option<Rest> {
    if let Some((command, restart)) = command
        && !sim.command(command, restart)
    {
        return None;
    }
    let mut first = sim.start()?;
    // Work that was cut goes on after the start, and takes effect at the one after it.
    let ordered = |p: &Place| matches!(p.stage, Stage::Copied | Stage::CopiedOut);
    for _ in 0..3 {
        if sim.state.places.iter().any(ordered) {
            first = sim.start()?;
        }
    }
    let left = sim.state.places.iter().any(ordered);
    assert!(!left, "never finished: {:?}", sim.state.places);
    let second = sim.start()?;
    assert_eq!(first, second, "changed by itself between two starts");
    Some(second)
}

/// Every state in which a power cut during `run` can leave the PC, and the one without a cut.
pub fn cuts_in(start: &Sim, run: impl FnOnce(&mut Sim)) -> Vec<Sim> {
    let mut sim = start.clone();
    sim.cuts = Some(vec![]);
    run(&mut sim);
    let mut cuts = sim.cuts.take().unwrap();
    cuts.push(sim);
    cuts
}

/// Different cuts often leave the same PC.
pub fn distinct(mut sims: Vec<Sim>) -> Vec<Sim> {
    let mut seen = BTreeSet::new();
    sims.retain(|sim| seen.insert(sim.fingerprint()));
    sims
}

pub fn cuts(start: &Sim, command: Option<(Command, bool)>) -> Vec<Sim> {
    cuts_in(start, |sim| drop(timeline(sim, command).unwrap()))
}

pub fn settle(mut sim: Sim, context: &str) -> Rest {
    sim.fuse = None;
    let rest = timeline(&mut sim, None).unwrap();
    sim.check_next_start(context);
    assert_eq!(sim.start().as_ref(), Some(&rest), "{context}");
    assert_eq!(sim.start().as_ref(), Some(&rest), "{context}");
    let resting = |p: &Place| {
        matches!(p.stage, Stage::Proven | Stage::Cleaned | Stage::Returned) || p.failed.is_some()
    };
    assert!(
        sim.state.places.iter().all(resting),
        "{context}: {:?}",
        sim.state.places
    );
    if let Mode::Frozen(_) = sim.state.mode {
        let known: Vec<_> = sim.state.layers.iter().map(|l| l.id).collect();
        assert_eq!(
            known.len(),
            sim.state.chain(sim.state.layer()).len(),
            "{context}: old layers left in the state"
        );
        let chain = sim.state.chain(sim.state.layer());
        for folder in chain.iter().flat_map(|id| sim.layers[id].folders.values()) {
            let left = folder.aside.is_some() || folder.returning.is_some();
            assert!(!left, "{context}: files left in a locked layer");
        }
        for place in sim.state.places.iter().filter(|p| p.stage.on_disk()) {
            if place.link.is_some() {
                continue;
            }
            let disk = sim.state.place_disk(place, sim.state.layer());
            assert_eq!(
                place.disks.len(),
                place.chain(disk).len(),
                "{context}: old disks left"
            );
        }
    }
    let cancelled = |p: &Place| p.link.is_some() && p.stage == Stage::Returned;
    assert!(
        !sim.state.places.iter().any(cancelled),
        "{context}: not cleaned up"
    );
    let links = sim
        .state
        .places
        .iter()
        .filter(|p| p.link.is_some_and(|l| !l.setup));
    let known: Vec<_> = links.map(|p| p.id).collect();
    let mut copies = sim.copies.keys().filter(|id| **id != PlaceId::MAX);
    assert!(
        copies.all(|id| known.contains(id)),
        "{context}: a copy that nobody knows of"
    );
    rest
}

/// First what to do now, then why, without the advice for a new freeze.
pub fn check_no_way_back(error: &anyhow::Error) {
    assert_eq!(
        format!("{error:#}"),
        "There is no room to go back. Make 40 GB of room. Why the freeze failed: There are errors \
         in its files."
    );
    let parts = error.downcast_ref::<NoWayBack>().unwrap();
    assert!(parts.why.starts_with("Why the freeze failed: "));
}

/// Set by [`full_sweep`]. The short sweep is for every day.
const FULL: &str = "REWIND_FULL_SWEEP";

/// Runs all tests of this file again with the full sweep.
pub fn full_sweep() {
    let tests = std::env::current_exe().unwrap();
    let mut run = std::process::Command::new(tests);
    assert!(run.env(FULL, "1").status().unwrap().success());
}

/// Cuts the power before every operation, and again before every operation of the recovery.
pub fn cut_everywhere(start: Sim, command: Option<Command>, before: Rest, after: Rest) {
    let restarts: &[bool] = match command {
        Some(_) => &[true, false],
        // Nobody asks for a restart.
        None => &[false],
    };
    // Today without a menu. Then with it: Windows 10 starts the first line, which was measured. The
    // full sweep also has the default, and both in turn as when a person chooses.
    let menus: &[Option<u32>] = match std::env::var_os(FULL) {
        Some(_) => &[
            None,
            Some(!0),
            Some(0),
            Some(0x5555_5555),
            Some(0xAAAA_AAAA),
        ],
        None => &[None, Some(!0)],
    };
    std::thread::scope(|threads| {
        for &restart in restarts {
            for plug_pulled in [false, true] {
                for &menu in menus {
                    let mut start = match menu {
                        Some(choices) if !start.stuck_default => start.clone().with_menu(choices),
                        _ => start.clone(),
                    };
                    start.plug_pulled = plug_pulled;
                    let command = command.map(|c| (c, restart));
                    let (before, after) = (&before, &after);
                    threads.spawn(move || Sweep { before, after }.run(&start, command));
                }
            }
        }
    });
}

/// Different cuts often leave the same PC, also in other sweeps, and it always goes on in the same way.
static SETTLED: LazyLock<Mutex<HashMap<Fingerprint, Rest>>> = LazyLock::new(Mutex::default);
static SWEPT: LazyLock<Mutex<HashSet<Fingerprint>>> = LazyLock::new(Mutex::default);

pub fn settle_once(sim: &Sim, context: &str) -> Rest {
    let fingerprint = sim.fingerprint();
    if let Some(rest) = SETTLED.lock().unwrap().get(&fingerprint) {
        return rest.clone();
    }
    let rest = settle(sim.clone(), context);
    let mut settled = SETTLED.lock().unwrap();
    settled.insert(fingerprint, rest.clone());
    rest
}

pub struct Sweep<'a> {
    before: &'a Rest,
    after: &'a Rest,
}

impl Sweep<'_> {
    fn run(&self, start: &Sim, command: Option<(Command, bool)>) {
        let (before, after) = (self.before, self.after);
        assert_eq!(timeline(&mut start.clone(), command).as_ref(), Some(after));
        let mut happened = false;
        for (first, sim) in cuts(start, command).iter().enumerate() {
            let context = format!("cut {first}");
            let rest = settle_once(sim, &context);
            // Once the command took effect it must not be undone by a later cut.
            assert!(
                rest == *after || (rest == *before && !happened),
                "{context}: {rest:?}"
            );
            assert!(
                first > 0 || rest == *before,
                "took effect before doing anything"
            );
            happened |= rest == *after && before != after;
            Self::other_starts(sim, &rest, &context);

            let fingerprint = sim.fingerprint();
            if SWEPT.lock().unwrap().contains(&fingerprint) {
                continue;
            }
            for (second, sim) in cuts(sim, None).iter().enumerate() {
                let context = format!("cuts {first}, {second}");
                assert_eq!(settle_once(sim, &context), rest, "{context}");
                if std::env::var_os(FULL).is_some() {
                    Self::other_starts(sim, &rest, &context);
                }
            }
            SWEPT.lock().unwrap().insert(fingerprint);
        }
    }

    /// The next start fails, or somebody looks into the original Windows first.
    pub fn other_starts(sim: &Sim, rest: &Rest, context: &str) {
        if !sim.has_menu {
            return;
        }
        let mut failed = sim.clone();
        failed.lose_one_time_start();
        assert_eq!(
            settle_once(&failed, context),
            *rest,
            "{context}, failed start"
        );
        let mut original = sim.clone();
        original.start_from_menu(BootTarget::Original);
        assert_eq!(
            settle_once(&original, context),
            *rest,
            "{context}, original"
        );
    }
}
