//! "Drives and folders" after setup.

use super::{App, Event, Page, lay_out};
use crate::{
    look::{
        Button, Chip, Look, MUTED, PALE, heading, inside, regular, strong, text_block,
        with_footer_buttons,
    },
    model::{Action, Failure, State},
    places::{self, Offer, Place, PlaceId, PlaceJob},
};
use egui::{Align, Label, Layout, Rect, Sense, Stroke, Ui, pos2, vec2};
use rewind_core::status::{DriveMode, Protection, Status};

/// What the two settings mean. Said once, above the list.
pub const WORDS: &str = "Always THAWED is never wiped. Right for a games drive. FROZEN goes back to \
                         how it was at every restart. Game updates on it are lost too.";

const BUTTON: f32 = 88.0;
const BUTTON_GAP: f32 = 8.0;
/// The scroll bar appears after the first one and can make the page longer.
const SCROLL_FRAMES: u8 = 3;
const CHIPS: f32 = 176.0;
const GAP: f32 = 12.0;

/// What the last refusal is about, so that it is shown there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum About {
    Place(PlaceId),
    /// An old copy of a folder.
    Copy(u32),
    /// A folder that is not on the list.
    Path(String),
}

pub fn state(mode: DriveMode) -> State {
    match mode {
        DriveMode::Frozen => State::Frozen,
        DriveMode::AlwaysThawed => State::Thawed,
    }
}

impl App {
    pub(super) fn places_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect, status: &Status) {
        let mut next = None;
        let mut back = false;
        let first = self.take_focus();
        let content = |ui: &mut Ui| {
            self.notice(ui);
            ui.spacing_mut().item_spacing.y = 3.0;
            heading(ui, "Drives and folders");
            let text = if status.protection == Protection::Thawed {
                "This PC is THAWED now, and so are all drives and folders. These settings work \
                 again after you freeze it."
            } else {
                WORDS
            };
            text_block(ui, regular(text, 16.0));

            line(ui);
            windows_drive(ui);
            let drives = places::drives(status);
            for place in &drives {
                self.place(ui, place, status, &mut next);
            }
            if drives.is_empty() {
                line(ui);
                text_block(
                    ui,
                    regular(
                        "No other drive can be frozen on this PC now. Drives that are not listed are never wiped.",
                        16.0,
                    ),
                );
            }

            line(ui);
            let folders = places::folders(status);
            let text = if folders.is_empty() {
                "None. A folder can have another setting than its drive."
            } else {
                "These have another setting than their drive."
            };
            if folders_heading(ui, text, self.picking) {
                // Asked first, so that nobody chooses a folder in vain.
                if status.protection == Protection::Thawed {
                    self.pick_folder();
                } else {
                    next = Some(Page::ThawFirst);
                }
            }
            for place in &folders {
                self.place(ui, place, status, &mut next);
            }
            if let Some((About::Path(path), failure)) = self.refused.clone() {
                line(ui);
                text_block(ui, strong(&path, 17.0));
                self.refusal(ui, &failure);
            }
            self.old_copies(ui, status, &mut next);
        };
        with_footer_buttons(ui, area, footer, content, |ui| {
            let button = Button::new("Back", Look::Plain).size(110.0, 46.0).show(ui);
            if first {
                button.request_focus();
            }
            back = button.clicked();
        });
        if back {
            self.close_page();
        } else if let Some(page) = next {
            self.refused = None;
            self.notice = None;
            self.open(page);
        }
    }

    fn place(&mut self, ui: &mut Ui, place: &Place, status: &Status, next: &mut Option<Page>) {
        let ask = |job| Some(Page::Confirm(Action::Place(job)));
        line(ui);
        let offers = place.offers();
        let spoken: Vec<_> = (offers.iter())
            .map(|offer| match offer {
                Offer::Change => format!("Change {}, now {}", place.name, places::word(place.mode)),
                Offer::Keep => format!("Keep {} on the list", place.name),
                Offer::Remove => format!("Remove {} from the list", place.name),
            })
            .collect();
        let labels = offers.iter().map(|offer| match offer {
            Offer::Change => "Change",
            Offer::Keep => "Keep",
            Offer::Remove => "Remove",
        });
        let buttons: Vec<_> = labels.zip(spoken.iter().map(String::as_str)).collect();
        let folders = places::folders(status);
        let is_wide = folders.iter().any(|folder| folder.offers().len() == 2);
        let columns = if is_wide { 2 } else { 1 };
        let mode = Some(place.mode);
        let used = row(ui, &place.name, &place.facts, mode, &buttons, columns);
        match (used.map(|index| offers[index]), place.id) {
            (Some(Offer::Change), _) if place.needs_thawed_pc(status.protection) => {
                *next = Some(Page::ThawFirst);
            }
            (Some(Offer::Change), _) => {
                *next = ask(PlaceJob::Set(place.id, place.other_mode()));
            }
            (Some(Offer::Keep), _) => {
                *next = ask(PlaceJob::Set(place.id, DriveMode::AlwaysThawed));
            }
            (Some(Offer::Remove), PlaceId::Folder(id)) => {
                let must_thaw = place.prepared && status.protection != Protection::Thawed;
                if let Some(message) = places::cannot_remove(place, &status.drives) {
                    let detail = None;
                    self.refuse(
                        About::Place(place.id),
                        Failure {
                            message,
                            detail,
                            ..Default::default()
                        },
                    );
                } else if must_thaw {
                    // Moving its files back works only while the PC is THAWED.
                    *next = Some(Page::ThawFirst);
                } else {
                    *next = ask(PlaceJob::Forget(id));
                }
            }
            _ => {}
        }
        if let Some(pending) = place.pending() {
            text_block(ui, strong(pending, 16.0));
        }
        if let Some(note) = &place.note {
            text_block(ui, strong(note, 16.0));
        }
        // The reason of a drive is in its facts.
        if let (PlaceId::Folder(_), Some(reason)) = (place.id, &place.refusal)
            && offers.is_empty()
        {
            text_block(ui, regular(&format!("Cannot be changed: {reason}"), 16.0));
        }
        if let Some(drive) = place.same_as {
            let text = format!("Drive {drive}: has the same setting, so this changes nothing now.");
            text_block(ui, regular(&text, 16.0));
        }
        if let Some(size) = place.old_files_gb {
            let text = format!(
                "The files are moved. The old files still use {size} GB. Delete them when you \
                 have checked that everything works."
            );
            text_block(ui, regular(&text, 16.0));
            let name = format!("Delete the old files of {}", place.name);
            let button = Button::new("Delete the old files", Look::Plain).id(("clean", &name));
            if button.spoken(&name).show(ui).clicked() {
                *next = ask(PlaceJob::Clean(place.id));
            }
        }
        if let Some((about, failure)) = self.refused.clone()
            && about == About::Place(place.id)
        {
            self.refusal(ui, &failure);
        }
    }

    /// Copies of folders on C: that no folder uses any more.
    fn old_copies(&mut self, ui: &mut Ui, status: &Status, next: &mut Option<Page>) {
        if status.old_copies.is_empty() {
            return;
        }
        line(ui);
        text_block(ui, strong("Old copies", 17.0));
        let text = "Rewind kept these files from earlier. They take space.";
        text_block(ui, regular(text, 16.0));
        for copy in &status.old_copies {
            line(ui);
            let mut facts: Vec<String> = Vec::new();
            facts.extend(copy.size_gb.map(|size| format!("{size} GB")));
            if copy.needed {
                facts.push("Needed for Undo last update".into());
            }
            let spoken = format!("Delete the old copy of {}", copy.path);
            let button = (!copy.needed).then_some(("Delete", spoken.as_str()));
            let deleted = ui.push_id(copy.id, |ui| {
                row(
                    ui,
                    &copy.path,
                    &facts.join(". "),
                    None,
                    button.as_slice(),
                    1,
                )
            });
            if deleted.inner.is_some() {
                *next = Some(Page::Confirm(Action::Place(PlaceJob::DeleteCopy(copy.id))));
            }
            if let Some((about, failure)) = self.refused.clone()
                && about == About::Copy(copy.id)
            {
                self.refusal(ui, &failure);
            }
        }
    }

    pub(super) fn refuse(&mut self, about: About, failure: Failure) {
        self.refused = Some((about, failure));
        self.scroll_to_refusal = SCROLL_FRAMES;
    }

    fn refusal(&mut self, ui: &mut Ui, failure: &Failure) {
        let shown = ui.scope(|ui| {
            self.failure(ui, failure);
            let close = Button::new("Close this message", Look::Link);
            close.show(ui).clicked()
        });
        self.scroll_to(ui, shown.response.rect);
        if shown.inner {
            self.refused = None;
        }
    }

    pub(super) fn scroll_to(&mut self, ui: &Ui, message: Rect) {
        if self.scroll_to_refusal > 0 {
            self.scroll_to_refusal -= 1;
            ui.scroll_to_rect(message, None);
            ui.request_repaint();
        }
    }

    pub(super) fn pick_folder(&mut self) {
        if !self.picking {
            self.picking = true;
            self.work(|backend, send| send(Event::Folder(backend.pick_folder())));
        }
    }

    pub(super) fn picked(&mut self, folder: Option<String>) {
        self.picking = false;
        let (Some(path), Some(status)) = (folder, self.known().cloned()) else {
            return;
        };
        if status.protection == Protection::NotInstalled {
            self.setup.add(path, &status.drives);
            if self.setup.refused.is_some() {
                self.scroll_to_refusal = SCROLL_FRAMES;
            }
            return;
        }
        if self.page != Page::Places || self.access.is_none() {
            return;
        }
        if status.protection != Protection::Thawed {
            return self.open(Page::ThawFirst);
        }
        let mut listed = status.folders.iter();
        let setting = if listed.any(|folder| places::same_path(&folder.path, &path)) {
            Err("This folder is already on the list.".to_owned())
        } else {
            places::setting_for(&path, &status.drives)
        };
        match setting {
            Ok(mode) => {
                self.setup.added = path;
                self.refused = None;
                self.open(if self.backend.is_administrator() {
                    Page::Confirm(Action::Place(PlaceJob::Add(mode)))
                } else {
                    Page::Administrator
                });
            }
            Err(message) => {
                let detail = None;
                self.refuse(
                    About::Path(path),
                    Failure {
                        message,
                        detail,
                        ..Default::default()
                    },
                );
            }
        }
    }

    /// The first time, the files are moved, and customers must not change them meanwhile.
    pub(super) fn thaw_first_screen(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        footer: Rect,
        status: &Status,
    ) {
        let first = self.take_focus();
        let can_thaw = status.protection == Protection::Frozen;
        let content = |ui: &mut Ui| {
            text_block(ui, strong("Thaw this PC first", 25.0));
            ui.add_space(6.0);
            let text = "Rewind has to move files for this, and that works only while this PC is \
                        THAWED.";
            text_block(ui, regular(text, 17.0));
            ui.add_space(4.0);
            let text = if can_thaw {
                "Thaw the PC, then open “Drives and folders” again."
            } else {
                "Go back to the Windows for customers and thaw the PC there. Then open “Drives \
                 and folders” again."
            };
            text_block(ui, regular(text, 17.0));
        };
        let thaw = can_thaw.then_some("Thaw PC");
        match back_or(ui, first, area, footer, content, thaw) {
            Some(true) => self.open(Page::Confirm(Action::Thaw)),
            Some(false) => self.close_page(),
            None => {}
        }
    }

    pub(super) fn administrator_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect) {
        let first = self.take_focus();
        let refused = self.refused.clone();
        let folder = self.setup.added.clone();
        let content = |ui: &mut Ui| {
            text_block(ui, strong("Add a folder as Windows administrator", 25.0));
            ui.add_space(6.0);
            text_block(ui, regular(&folder, 17.0));
            ui.add_space(4.0);
            let text = "Windows asks for an administrator first. Then Rewind opens again and asks \
                        for the owner password.";
            text_block(ui, regular(text, 17.0));
            if let Some((About::Path(_), failure)) = &refused {
                ui.add_space(6.0);
                self.failure(ui, failure);
            }
        };
        match back_or(ui, first, area, footer, content, Some("Continue")) {
            Some(true) => self.open_as_administrator(Some(folder)),
            Some(false) => self.close_page(),
            None => {}
        }
    }

    /// Opens a new window with more rights. This one closes when Windows has started it.
    pub(super) fn open_as_administrator(&mut self, folder: Option<String>) {
        if !self.opening {
            self.opening = true;
            self.work(move |backend, send| {
                let opened = backend.open_as_administrator(folder.as_deref());
                send(Event::Administrator(opened));
            });
        }
    }
}

pub fn line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, PALE));
}

fn windows_drive(ui: &mut Ui) {
    row(ui, "C:", "Windows. Always follows this PC.", None, &[], 1);
}

/// Title and text of the folder list with "Add a folder" beside them. Returns whether that was used.
pub fn folders_heading(ui: &mut Ui, text: &str, picking: bool) -> bool {
    let label = if picking {
        "Choose a folder…"
    } else {
        "Add a folder"
    };
    ui.horizontal(|ui| {
        let layout = Layout::right_to_left(Align::Center);
        ui.with_layout(layout, |ui| {
            let button = Button::new(label, Look::Plain).id("add folder");
            let clicked = button.show(ui).clicked();
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                text_block(ui, strong("Folders with their own setting", 17.0));
                text_block(ui, regular(text, 16.0));
            });
            clicked
        })
        .inner
    })
    .inner
}

/// Name and facts, the setting, and buttons with their spoken names. Returns the one that was used.
/// `columns` is the room for buttons, so that all rows of a list line up.
pub fn row(
    ui: &mut Ui,
    name: &str,
    facts: &str,
    mode: Option<DriveMode>,
    buttons: &[(&str, &str)],
    columns: usize,
) -> Option<usize> {
    let buttons_width = columns as f32 * (BUTTON + BUTTON_GAP) - BUTTON_GAP;
    let right = if mode.is_some() || !buttons.is_empty() {
        CHIPS + buttons_width + 2.0 * GAP
    } else {
        0.0
    };
    let width = ui.available_width() - right;
    let title = lay_out(ui, strong(name, 17.0), width);
    // Short names have their facts beside them, paths below.
    let is_short = title.size().x < 60.0;
    let indent = if is_short { 44.0 } else { 0.0 };
    let facts = lay_out(ui, regular(facts, 16.0).color(MUTED), width - indent);
    let below = if facts.text().is_empty() {
        0.0
    } else {
        facts.size().y
    };
    let text = if is_short {
        title.size().y.max(facts.size().y)
    } else {
        title.size().y + below
    };
    let height = text.max(if mode.is_some() { 38.0 } else { 26.0 });
    let size = vec2(ui.available_width(), height);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let top = area.center().y - text / 2.0;
    let facts_at = if is_short {
        pos2(area.left() + indent, area.center().y - facts.size().y / 2.0)
    } else {
        pos2(area.left(), top + title.size().y)
    };
    let title_at = pos2(area.left(), top);
    for (at, text) in [(title_at, title), (facts_at, facts)] {
        inside(ui, Rect::from_min_size(at, text.size()), |ui| {
            ui.add(Label::new(text))
        });
    }
    if let Some(mode) = mode {
        let left = area.right() - buttons_width - GAP - CHIPS;
        Chip::new(ui, state(mode), places::word(mode)).paint(ui, left, area.center().y);
    }
    // Two old copies can have the same name.
    let list = ui.scope_id();
    let mut used = None;
    for (index, (label, spoken)) in buttons.iter().enumerate() {
        let left = area.right() - buttons_width + index as f32 * (BUTTON + BUTTON_GAP);
        let button = Rect::from_min_size(pos2(left, area.center().y - 19.0), vec2(BUTTON, 38.0));
        inside(ui, button, |ui| {
            let button = Button::new(label, Look::Plain)
                .id((list, label, name))
                .size(BUTTON, 38.0)
                .spoken(spoken);
            if button.show(ui).clicked() {
                used = Some(index);
            }
        });
    }
    used
}

/// `Some(true)` for the main button.
fn back_or(
    ui: &mut Ui,
    first: bool,
    area: Rect,
    footer: Rect,
    content: impl FnOnce(&mut Ui),
    main: Option<&str>,
) -> Option<bool> {
    let mut answer = None;
    with_footer_buttons(ui, area, footer, content, |ui| {
        let back = Button::new("Back", Look::Plain).size(110.0, 46.0).show(ui);
        if first {
            back.request_focus();
        }
        if back.clicked() {
            answer = Some(false);
        }
        if let Some(main) = main
            && Button::new(main, Look::Main)
                .size(140.0, 46.0)
                .show(ui)
                .clicked()
        {
            answer = Some(true);
        }
    });
    answer
}
