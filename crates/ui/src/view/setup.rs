//! Step 1 of setup: what stays and what is wiped, and the size.

use super::{
    App, Page, PasswordPage,
    places::{WORDS, folders_heading, line, row},
};
use crate::{
    look::{RED, heading, regular, ring, strong, text_block},
    model::SetupChoices,
    places,
};
use egui::{FontId, TextEdit, Ui, vec2};
use rewind_core::status::{Drive, DriveMode, Status};

/// The smallest and largest size `rewind.exe setup` accepts.
const SMALLEST_GB: u64 = 30;
const LARGEST_GB: u64 = 2000;

#[derive(Default)]
pub struct SetupForm {
    own_size: bool,
    size: String,
    frozen_drives: Vec<char>,
    folders: Vec<Chosen>,
    /// The last folder that could not be added, and why.
    pub(super) refused: Option<(String, String)>,
    /// The folder to add to the list after setup.
    pub added: String,
    focus_size: bool,
}

struct Chosen {
    path: String,
    mode: DriveMode,
    /// The drive has the same setting now, so the folder has no effect.
    same_as_drive: bool,
}

impl SetupForm {
    pub fn demo() -> Self {
        let folder = |path: &str, mode| Chosen {
            path: path.into(),
            mode,
            same_as_drive: false,
        };
        Self {
            folders: vec![
                folder(
                    r"C:\Program Files (x86)\Steam\steamapps\common",
                    DriveMode::AlwaysThawed,
                ),
                folder(r"D:\School computers", DriveMode::Frozen),
            ],
            ..Self::default()
        }
    }

    pub fn choices(&self) -> SetupChoices {
        SetupChoices {
            size_gb: self
                .own_size
                .then(|| self.size.trim().parse().ok())
                .flatten(),
            keep_outside: self.paths(DriveMode::AlwaysThawed),
            freeze_drives: self.frozen_drives.clone(),
            freeze_folders: self.paths(DriveMode::Frozen),
            added: self.added.clone(),
            check_account: None,
        }
    }

    fn paths(&self, mode: DriveMode) -> Vec<String> {
        let folders = self.folders.iter();
        folders
            .filter(|folder| folder.mode == mode && !folder.same_as_drive)
            .map(|folder| folder.path.clone())
            .collect()
    }

    /// The drives with the settings chosen on this page.
    fn chosen_drives(&self, drives: &[Drive]) -> Vec<Drive> {
        let choose = |drive: &Drive| {
            let mut drive = drive.clone();
            drive.next_mode = if self.frozen_drives.contains(&drive.letter) {
                DriveMode::Frozen
            } else {
                DriveMode::AlwaysThawed
            };
            drive
        };
        drives.iter().map(choose).collect()
    }

    pub fn add(&mut self, path: String, drives: &[Drive]) {
        let is_listed = |folder: &Chosen| places::same_path(&folder.path, &path);
        let setting = if self.folders.iter().any(is_listed) {
            Err("This folder is already on the list.".to_owned())
        } else {
            places::setting_for(&path, &self.chosen_drives(drives))
        };
        match setting {
            Ok(mode) => {
                self.refused = None;
                self.folders.push(Chosen {
                    path,
                    mode,
                    same_as_drive: false,
                });
            }
            Err(reason) => self.refused = Some((path, reason)),
        }
    }

    pub fn set_drive(&mut self, letter: char, mode: DriveMode, drives: &[Drive]) {
        self.frozen_drives.retain(|&drive| drive != letter);
        if mode == DriveMode::Frozen {
            self.frozen_drives.push(letter);
            self.frozen_drives.sort_unstable();
        }
        let drives = self.chosen_drives(drives);
        for folder in &mut self.folders {
            folder.same_as_drive = places::setting_for(&folder.path, &drives) != Ok(folder.mode);
        }
        self.refused = None;
    }

    /// The choices again, before setup starts.
    pub fn repeat_choices(&self, ui: &mut Ui, drives: &[Drive]) {
        let kept = self.paths(DriveMode::AlwaysThawed);
        let mut frozen: Vec<String> = self.frozen_drives.iter().map(|d| format!("{d}:")).collect();
        frozen.extend(self.paths(DriveMode::Frozen));
        let thawed: Vec<String> = drives
            .iter()
            .filter(|drive| !self.frozen_drives.contains(&drive.letter))
            .map(|drive| format!("{}:", drive.letter))
            .collect();
        ui.add_space(6.0);
        if kept.is_empty() {
            let text = "You did not choose a folder on drive C: to keep. Game updates on drive C: \
                        will be wiped at every restart.";
            text_block(ui, strong(text, 17.0));
        }
        let never = [thawed, kept].concat();
        if !never.is_empty() {
            text_block(ui, strong("Always THAWED, never wiped:", 17.0));
            text_block(ui, regular(&never.join("\n"), 17.0));
        }
        if !frozen.is_empty() {
            text_block(ui, strong("Also FROZEN, wiped at every restart:", 17.0));
            text_block(ui, regular(&frozen.join("\n"), 17.0));
            let text = "Their files are moved into Rewind first. The original files stay until \
                        you delete them in “Drives and folders”.";
            text_block(ui, regular(text, 17.0));
        }
    }

    pub fn choose_size(&mut self, size: u32) {
        (self.own_size, self.size) = (true, size.to_string());
    }

    fn size_problem(&self, free_gb: u64) -> Option<String> {
        self.own_size
            .then(|| size_problem(&self.size, free_gb))
            .flatten()
    }
}

fn size_problem(text: &str, free_gb: u64) -> Option<String> {
    match text.trim().parse::<u64>() {
        // 0 means that it could not be read. Then `rewind.exe` decides.
        Ok(size) if free_gb > 0 && size > free_gb => {
            Some(format!("Too big. {free_gb} GB is free."))
        }
        Ok(size) if size > LARGEST_GB => Some(format!("Type {LARGEST_GB} or less.")),
        Ok(size) if size >= SMALLEST_GB => None,
        _ => Some(format!("Type {SMALLEST_GB} or more.")),
    }
}

impl App {
    pub(super) fn finish_first_step(&mut self) {
        let free = self.known().map_or(0, |status| status.free_gb);
        if self.setup.size_problem(free).is_some() {
            self.setup.focus_size = true;
        } else {
            self.open(Page::Password(PasswordPage::Create));
        }
    }

    fn drive_choice(&mut self, ui: &mut Ui, drive: &Drive, drives: &[Drive]) {
        let mode = if self.setup.frozen_drives.contains(&drive.letter) {
            DriveMode::Frozen
        } else {
            DriveMode::AlwaysThawed
        };
        let name = format!("{}:", drive.letter);
        let facts = places::drive_facts(drive);
        let spoken = format!("Change drive {name}, now {}", places::word(mode));
        let button = drive.cannot_freeze.is_none();
        let button = button.then_some(("Change", spoken.as_str()));
        line(ui);
        if row(ui, &name, &facts, Some(mode), button.as_slice(), 1).is_some() {
            self.setup
                .set_drive(drive.letter, places::opposite(mode), drives);
        }
    }

    pub(super) fn setup_form(&mut self, ui: &mut Ui, status: &Status) {
        ui.spacing_mut().item_spacing.y = 4.0;
        heading(ui, &self.step(None, "What to keep"));
        let text = "After setup, everything on drive C: is wiped at every restart, also the \
                    desktop and Documents.";
        text_block(ui, regular(text, 16.0));

        if status.drives.is_empty() {
            text_block(
                ui,
                regular(
                    "No other drive can be frozen on this PC now. Drives that are not listed are never wiped.",
                    16.0,
                ),
            );
        } else {
            ui.add_space(6.0);
            text_block(ui, strong("Other drives", 17.0));
            text_block(ui, regular(WORDS, 16.0));
        }
        for drive in &status.drives {
            self.drive_choice(ui, drive, &status.drives);
        }

        line(ui);
        let text = "Add the games folders on drive C:, so that they are never wiped.";
        let add = folders_heading(ui, text, self.picking);
        if add {
            self.pick_folder();
        }
        let mut removed = None;
        for (index, folder) in self.setup.folders.iter().enumerate() {
            let facts = if folder.same_as_drive {
                "Its drive has the same setting now, so this changes nothing."
            } else {
                ""
            };
            let spoken = format!("Remove {} from the list", folder.path);
            line(ui);
            let button = [("Remove", spoken.as_str())];
            if row(ui, &folder.path, facts, Some(folder.mode), &button, 1).is_some() {
                removed = Some(index);
            }
        }
        if let Some(index) = removed {
            self.setup.folders.remove(index);
        }
        if let Some((path, reason)) = self.setup.refused.clone() {
            line(ui);
            let shown = ui.scope(|ui| {
                text_block(ui, strong(&path, 17.0));
                text_block(ui, strong(&format!("Not added. {reason}"), 16.0).color(RED));
            });
            self.scroll_to(ui, shown.response.rect);
        }

        line(ui);
        let radio = |ui: &mut Ui, value: &mut bool, choice: bool, text: &str| {
            let response = ui.radio_value(value, choice, regular(text, 16.0));
            ring(ui, &response, response.rect);
            response.clicked()
        };
        ui.horizontal(|ui| {
            ui.label(strong("Space for Windows and programs", 17.0));
            ui.add_space(8.0);
            radio(ui, &mut self.setup.own_size, false, "Standard size");
            ui.add_space(16.0);
            if radio(ui, &mut self.setup.own_size, true, "Choose the size") {
                self.setup.focus_size = true;
            }
            if self.setup.own_size {
                let field = TextEdit::singleline(&mut self.setup.size)
                    .font(FontId::proportional(16.0))
                    .char_limit(4)
                    .desired_width(64.0)
                    .margin(vec2(8.0, 5.0));
                let field = ui.add(field);
                field.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Size in GB")
                });
                if std::mem::take(&mut self.setup.focus_size) {
                    field.request_focus();
                }
                ring(ui, &field, field.rect);
                ui.label(regular("GB", 16.0));
                if let Some(problem) = self.setup.size_problem(status.free_gb) {
                    text_block(ui, strong(&problem, 15.0).color(RED));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_is_checked_before_setup_can_start() {
        for bad in ["", "abc", "0", "29", "-5", "1.5"] {
            assert!(
                size_problem(bad, 200).unwrap().contains("30 or more"),
                "{bad}"
            );
        }
        assert!(size_problem("201", 200).unwrap().contains("200 GB is free"));
        assert!(size_problem("2001", 9000).unwrap().contains("2000 or less"));
        assert_eq!(size_problem(" 64 ", 200), None);
    }
}
