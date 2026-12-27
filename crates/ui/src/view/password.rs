//! Signing in and out, and choosing a password.

use super::{App, Event, Notice, Page, PasswordPage};
use crate::{
    look::{
        Button, INK, Look, MUTED, RED, banner, draw_symbol, heading, link, regular, ring,
        scrolling, strong, text_block, with_buttons, with_footer_buttons,
    },
    model::{self, Action, Failure, NewPasswordProblem, PasswordJob, Refused, State},
    secret::{self, Secret},
};
use egui::{
    Align, Color32, FontId, Id, Key, Layout, Rect, TextEdit, Ui, UiBuilder,
    text::{CCursor, CCursorRange},
    vec2,
};
use rewind_core::status::{Outcome, Status};
use std::time::{Duration, Instant};

/// If the button does not work. This still needs a test on a real PC, because setup hides the
/// menu for choosing Windows.
const FALLBACK: &str = "If the button does not work: hold the Shift key and choose Restart in the \
                        Start menu. Then choose “Use another operating system” and “Original \
                        Windows (owner only)”.";

const NO_PASSWORD: &str = "No owner password on this PC";

pub const REMOVE_UNFINISHED: &str = "Remove the unfinished setup";

const FIELD: egui::Vec2 = vec2(360.0, 46.0);
const SHOW: egui::Vec2 = vec2(86.0, 46.0);
/// Where several fields are on a page, their names are on the left, so that they all fit.
const NAMES: f32 = 190.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The password in use now.
    Old,
    New,
    Again,
    /// The password for the original Windows.
    Original,
    OriginalAgain,
    /// The password that an administrator of Windows has now.
    Windows,
}

/// What the line under a field says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Message {
    #[default]
    None,
    Empty,
    Wrong,
    WaitIsOver,
    Failed(Failure),
    New(NewPasswordProblem),
}

#[derive(Default)]
pub struct PasswordForm {
    pub old: Secret,
    pub new: Secret,
    pub again: Secret,
    pub original: Secret,
    pub original_again: Secret,
    pub windows: Secret,
    pub show: bool,
    pub message: Message,
    message_was_shown: bool,
    /// The field to put the cursor in, and whether to select what is in it.
    pub focus: Option<(Field, bool)>,
}

impl PasswordForm {
    pub fn is_empty(&self) -> bool {
        [
            &self.old,
            &self.new,
            &self.again,
            &self.original,
            &self.original_again,
            &self.windows,
        ]
        .into_iter()
        .all(Secret::is_empty)
    }

    fn text(&mut self, field: Field) -> &mut Secret {
        match field {
            Field::Old => &mut self.old,
            Field::New => &mut self.new,
            Field::Again => &mut self.again,
            Field::Original => &mut self.original,
            Field::OriginalAgain => &mut self.original_again,
            Field::Windows => &mut self.windows,
        }
    }

    /// The field that the message is about.
    fn wrong_field(&self) -> Field {
        match self.message {
            Message::New(NewPasswordProblem::TooShort) => Field::New,
            Message::New(NewPasswordProblem::NotTheSame) => Field::Again,
            _ => Field::Old,
        }
    }
}

impl App {
    pub(super) fn sign_out(&mut self) {
        self.access = None;
        self.original_password = None;
        self.notice = None;
        self.was_signed_out = false;
        self.open(Page::Home);
    }

    pub(super) fn sign_out_when_unused(&mut self, ui: &Ui) {
        let busy = self.running.is_some() || self.restarting.is_some() || self.checking_password;
        // Checked first: a mouse move after an hour must not keep the owner signed in.
        let is_over = !busy && self.last_use.elapsed() >= super::SIGN_OUT_AFTER;
        if busy || ui.input(|i| !i.events.is_empty()) {
            self.last_use = Instant::now();
        }
        if self.access.is_none() && self.typed.is_empty() {
            return;
        }
        if !is_over {
            let left = super::SIGN_OUT_AFTER.saturating_sub(self.last_use.elapsed());
            return ui.request_repaint_after(left);
        }
        let was_signed_in = self.access.is_some();
        self.sign_out();
        self.was_signed_out = was_signed_in;
    }

    /// Checks, changes or resets the password in the background.
    pub(super) fn send_password(&mut self, job: PasswordJob) {
        if self.checking_password || (job != PasswordJob::Reset && self.wait_until.is_some()) {
            return;
        }
        let typed = &self.typed;
        let (lines, right) = match job {
            PasswordJob::Check => (vec![typed.old.copy()], typed.old.copy()),
            PasswordJob::Change => (vec![typed.old.copy(), typed.new.copy()], typed.new.copy()),
            PasswordJob::Reset => (vec![typed.new.copy()], typed.new.copy()),
        };
        self.checking_password = true;
        self.typed.message = Message::None;
        self.work(move |backend, send| {
            let result = backend.run(&job.args(), &lines, &mut |_| {});
            send(Event::Password(job, right, result));
        });
    }

    pub(super) fn password_answer(
        &mut self,
        job: PasswordJob,
        right: Secret,
        result: Result<Outcome, Failure>,
    ) {
        self.checking_password = false;
        self.was_signed_out = false;
        self.typed.show = false;
        self.last_use = Instant::now();
        let failure = match result {
            Ok(_) => {
                // A change that ends after signing out must not sign in again.
                if job == PasswordJob::Change && self.access.is_none() {
                    return;
                }
                self.access = Some(right);
                match job {
                    PasswordJob::Check => {}
                    PasswordJob::Change => {
                        self.notice = Some(Notice::Done("Use the new password next time.".into()));
                    }
                    PasswordJob::Reset => {
                        self.notice = Some(Notice::Done("The new password is saved.".into()));
                    }
                }
                self.open(Page::Home);
                if let Some(folder) = self.folder_to_add.take() {
                    self.open(Page::Places);
                    self.picked(Some(folder));
                }
                return self.check();
            }
            Err(failure) => failure,
        };
        let field = if job == PasswordJob::Reset {
            Field::New
        } else {
            Field::Old
        };
        self.password_refused(field, failure);
    }

    pub(super) fn password_refused(&mut self, field: Field, failure: Failure) {
        match model::refused(failure) {
            Refused::Empty => {
                self.typed.message = Message::Empty;
                self.typed.focus = Some((field, false));
            }
            Refused::Wrong => {
                self.typed.message = Message::Wrong;
                self.typed.focus = Some((field, true));
            }
            Refused::Wait(time) => {
                self.typed.old.wipe();
                self.wait_until = Some(Instant::now() + time);
            }
            Refused::Other(failure) => {
                self.typed.message = Message::Failed(failure);
                self.typed.focus = Some((field, true));
            }
        }
    }

    /// The time until the next try. `rewind.exe` decides, this is only for display.
    fn wait(&mut self, ui: &Ui) -> Option<Duration> {
        let left = self.wait_until?.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.wait_until = None;
            self.typed.message = Message::WaitIsOver;
            self.typed.focus = Some((Field::Old, false));
            return None;
        }
        // To the next full second, so that no number is skipped.
        let part = Duration::from_nanos(u64::from(left.subsec_nanos()));
        ui.request_repaint_after(part + Duration::from_millis(5));
        Some(left)
    }

    pub(super) fn sign_in_screen(&mut self, ui: &mut Ui, area: Rect, status: &Status) {
        let original = model::is_original(status);
        if !status.password_set {
            return self.no_password_screen(ui, area, original);
        }
        let wait = self.wait(ui);
        if self.take_focus() && self.typed.focus.is_none() {
            self.typed.focus = Some((Field::Old, false));
        }
        let (mut enter, mut clicked, mut reset) = (false, false, false);
        let mut administrator = false;
        let text = if self.checking_password {
            "Checking…"
        } else {
            "Sign in"
        };
        let signed_out = self.was_signed_out;
        with_buttons(
            ui,
            area,
            46.0,
            |ui| {
                if signed_out {
                    let text = "You were signed out after 5 minutes without use. This did not \
                                change the PC.";
                    text_block(ui, regular(text, 16.0));
                    ui.add_space(4.0);
                }
                heading(ui, "Owner password");
                enter = self.password_field(ui, Field::Old, "Owner password", wait.is_none());
                self.message_line(ui, wait);
                // Wrong tries by customers do not count for an administrator.
                if wait.is_some() && !self.backend.is_administrator() {
                    administrator = link(ui, "Open as Windows administrator");
                }
            },
            |ui| {
                ui.add_enabled_ui(wait.is_none(), |ui| {
                    let button = Button::new(text, Look::Main)
                        .id("sign in")
                        .size(140.0, 46.0);
                    clicked = button.show(ui).clicked();
                });
                if original {
                    let button = Button::new("Set a new password", Look::Plain).size(0.0, 46.0);
                    reset = button.show(ui).clicked();
                }
            },
        );
        if administrator {
            self.open_as_administrator(None);
        } else if reset {
            self.open(Page::Password(PasswordPage::Reset));
        } else if (enter || clicked) && wait.is_none() && !self.checking_password {
            if self.typed.old.is_empty() {
                self.typed.message = Message::Empty;
                self.typed.focus = Some((Field::Old, false));
            } else {
                self.send_password(PasswordJob::Check);
            }
        }
    }

    /// Setup stopped halfway. Only `uninstall` helps now, so nothing else is offered.
    pub(super) fn unfinished_screen(&mut self, ui: &mut Ui, area: Rect, status: &Status) {
        let asks = self.asks_password;
        let wait = self.wait(ui).filter(|_| asks);
        if self.take_focus() && asks && self.typed.focus.is_none() {
            self.typed.focus = Some((Field::Old, false));
        }
        let detail = match &self.setup_failure {
            Some(Failure {
                message, detail, ..
            }) => {
                let detail = detail.as_deref().unwrap_or_default();
                Some(format!("{message}\n{detail}"))
            }
            None => status.problem.clone(),
        };
        let (mut enter, mut clicked) = (false, false);
        with_buttons(
            ui,
            area,
            46.0,
            |ui| {
                self.notice(ui);
                banner(ui, RED, |ui| {
                    let text = "Setup did not finish. This PC still runs the original Windows.";
                    text_block(ui, strong(text, 17.0));
                    let text = "First remove what setup left behind. After that, you can start \
                                setup again.";
                    text_block(ui, regular(text, 16.0));
                });
                if asks {
                    ui.add_space(4.0);
                    text_block(ui, strong("Owner password that you chose for setup", 17.0));
                    enter = self.password_field(ui, Field::Old, "Owner password", wait.is_none());
                    self.message_line(ui, wait);
                }
                self.links_and_detail(ui, detail.as_deref(), |_| {});
            },
            |ui| {
                ui.add_enabled_ui(wait.is_none(), |ui| {
                    let button = Button::new(REMOVE_UNFINISHED, Look::Main).size(0.0, 46.0);
                    clicked = button.show(ui).clicked();
                });
            },
        );
        if (enter || clicked) && wait.is_none() {
            self.run(Action::Remove);
        }
    }

    fn no_password_screen(&mut self, ui: &mut Ui, area: Rect, original: bool) {
        scrolling(ui, area, |ui| {
            heading(ui, NO_PASSWORD);
            if !original {
                text_block(
                    ui,
                    regular("Set one from the original Windows on this PC.", 16.0),
                );
                ui.add_space(8.0);
                if self.has_start_menu() {
                    self.work_is_lost(ui);
                }
                let way = self.way_without_password();
                let button = Button::new(way.label(), Look::Main).size(0.0, 46.0);
                if button.show(ui).clicked() {
                    self.open(Page::Confirm(way));
                }
                ui.add_space(8.0);
                if way == Action::Menu {
                    return Self::start_menu_steps(ui);
                }
                return text_block(ui, regular(FALLBACK, 16.0));
            }
            ui.add_space(8.0);
            if Button::new("Set a new password", Look::Main)
                .size(0.0, 46.0)
                .show(ui)
                .clicked()
            {
                self.open(Page::Password(PasswordPage::Reset));
            }
        });
    }

    fn way_without_password(&self) -> Action {
        if self.has_start_menu() {
            Action::Menu
        } else {
            Action::Rescue
        }
    }

    fn work_is_lost(&self, ui: &mut Ui) {
        let lost = if self.state() == State::Frozen {
            "The PC restarts. Everything done on it since it started is lost, also open work."
        } else {
            "The PC restarts. Work that you did not save is lost."
        };
        text_block(ui, strong(lost, 16.0));
        ui.add_space(4.0);
    }

    /// The way without the owner password on a PC with a start menu.
    fn start_menu_steps(ui: &mut Ui) {
        let steps = [
            "A menu appears for 10 seconds. Choose “Original Windows (owner only)” there.",
            "Sign in with the password for the original Windows. It is not the password of Rewind.",
            "Open Rewind there and choose “Set a new password”.",
        ];
        for (index, step) in steps.iter().enumerate() {
            text_block(ui, regular(&format!("{}.  {step}", index + 1), 16.0));
            ui.add_space(2.0);
        }
        ui.add_space(4.0);
        let text = "Is that password lost too? Rewind has no way around it, so keep it on paper, away from this PC.";
        text_block(ui, regular(text, 16.0));
    }

    pub(super) fn forgot_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect) {
        let first = self.take_focus();
        let (mut back, mut restart) = (false, false);
        let way = self.way_without_password();
        let is_set = self.known().is_none_or(|status| status.password_set);
        let content = |ui: &mut Ui| {
            self.notice(ui);
            let (title, text) = if is_set {
                (
                    "Forgot the owner password?",
                    "Nobody can read the old password. You can set a new one from the original \
                     Windows on this PC. Games, updates and the state of the PC do not change.",
                )
            } else {
                (NO_PASSWORD, "Set one from the original Windows on this PC.")
            };
            heading(ui, title);
            text_block(ui, regular(text, 16.0));
            ui.add_space(4.0);
            if way == Action::Menu {
                self.work_is_lost(ui);
                return Self::start_menu_steps(ui);
            }
            let text = "In the original Windows, open Rewind and choose “Set a new password”.";
            text_block(ui, regular(text, 16.0));
            ui.add_space(4.0);
            text_block(ui, regular(FALLBACK, 15.0).color(MUTED));
        };
        with_footer_buttons(ui, area, footer, content, |ui| {
            let button = Button::new("Back", Look::Plain).size(110.0, 46.0).show(ui);
            if first {
                button.request_focus();
            }
            back = button.clicked();
            let button = Button::new(way.label(), Look::Main).size(0.0, 46.0);
            restart = button.show(ui).clicked();
        });
        if back {
            self.close_page();
        } else if restart {
            self.notice = None;
            self.open(Page::Confirm(way));
        }
    }

    pub(super) fn new_password_screen(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        footer: Rect,
        kind: PasswordPage,
    ) {
        const WRITE_IT_DOWN: &str = "Rewind asks for this password each time you open it. Write \
                                     it on paper and keep it away from this PC.";
        let (title, done) = match kind {
            PasswordPage::Create if self.accounts.is_none() => ("", "Checking…"),
            PasswordPage::Create => ("", "Next"),
            PasswordPage::Change => ("Change owner password", "Save new password"),
            PasswordPage::Reset => ("Set a new owner password", "Save new password"),
            PasswordPage::Original => return self.original_password_screen(ui, area, footer),
            PasswordPage::SignIn => return self.windows_password_screen(ui, area, footer),
            PasswordPage::Pin => return self.pin_screen(ui, area, footer),
            PasswordPage::Remove => return self.give_back_screen(ui, area, footer),
        };
        let title = match kind {
            PasswordPage::Create => self.step(Some(kind), "Owner password"),
            _ => title.to_owned(),
        };
        let change = kind == PasswordPage::Change;
        let wait = self.wait(ui).filter(|_| change);
        if self.take_focus() && self.typed.focus.is_none() {
            let first = if change { Field::Old } else { Field::New };
            self.typed.focus = Some((first, false));
        }
        let done = if self.checking_password {
            "Saving…"
        } else {
            done
        };
        let mut enter = false;
        let content = |ui: &mut Ui| {
            heading(ui, &title);
            if !change {
                text_block(ui, regular(WRITE_IT_DOWN, 16.0));
            }
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            if change && self.password_field(ui, Field::Old, "Old password", wait.is_none()) {
                self.typed.focus = Some((Field::New, false));
            }
            if self.password_field(ui, Field::New, "New password", true) {
                self.typed.focus = Some((Field::Again, false));
            }
            enter = self.password_field(ui, Field::Again, "Same password again", true);
            ui.add_space(-6.0);
            self.message_line(ui, wait);
        };
        let (mut back, mut next) = (false, false);
        with_footer_buttons(ui, area, footer, content, |ui| {
            back = Button::new("Back", Look::Plain)
                .size(110.0, 46.0)
                .show(ui)
                .clicked();
            ui.add_enabled_ui(wait.is_none(), |ui| {
                let button = Button::new(done, Look::Main)
                    .id("save password")
                    .size(140.0, 46.0);
                next = button.show(ui).clicked();
            });
        });
        if back {
            self.close_page();
        } else if (next || enter) && wait.is_none() && !self.checking_password {
            self.finish_new_password(kind);
        }
    }

    fn finish_new_password(&mut self, kind: PasswordPage) {
        let typed = &mut self.typed;
        if kind == PasswordPage::Change && typed.old.is_empty() {
            typed.message = Message::Empty;
            typed.focus = Some((Field::Old, false));
            return;
        }
        if let Err(problem) = model::check_new_password(typed.new.as_str(), typed.again.as_str()) {
            typed.message = Message::New(problem);
            typed.focus = Some((typed.wrong_field(), true));
            return;
        }
        match kind {
            // Which page is next is not known before the check of the accounts has ended.
            PasswordPage::Create if self.accounts.is_none() => {}
            PasswordPage::Create => self.open(self.setup_page_after(kind)),
            PasswordPage::Change => self.send_password(PasswordJob::Change),
            PasswordPage::Reset => self.send_password(PasswordJob::Reset),
            _ => {}
        }
    }

    /// The first field of a page also has the Show button. Returns whether Enter was pressed.
    pub(super) fn password_field(
        &mut self,
        ui: &mut Ui,
        field: Field,
        name: &str,
        on: bool,
    ) -> bool {
        if ui.input(|i| !i.focused) {
            self.typed.show = false;
        }
        let show = self.typed.show;
        let mut enter = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if self.page != Page::Home {
                let (_, place) = ui.allocate_space(vec2(NAMES - 10.0, FIELD.y));
                let name = strong(name, 17.0);
                let layout = Layout::left_to_right(Align::Center);
                ui.new_child(UiBuilder::new().max_rect(place).layout(layout))
                    .label(name);
            }
            let id = Id::unique(("password", field as u8));
            let edit = TextEdit::singleline(self.typed.text(field))
                .id(id)
                .password(!show)
                .char_limit(secret::MAX_CHARS)
                .font(FontId::proportional(20.0))
                .align(egui::Align2::LEFT_CENTER)
                .margin(vec2(14.0, 0.0))
                .min_size(FIELD)
                .desired_width(FIELD.x - 28.0);
            let response = ui.add_enabled(on, edit);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::PasswordInput, on, name));
            ring(ui, &response, response.rect);
            enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if response.changed() {
                self.typed.message = Message::None;
            }
            if let Some(mut state) = TextEdit::load_state(ui.ctx(), id) {
                // Undo would keep older texts in memory.
                state.clear_undoer();
                if on && let Some((_, select)) = self.typed.focus.take_if(|(f, _)| *f == field) {
                    let end = self.typed.text(field).as_str().chars().count();
                    let from = if select { 0 } else { end };
                    let range = CCursorRange::two(CCursor::new(from), CCursor::new(end));
                    state.cursor.set_char_range(Some(range));
                    response.request_focus();
                    // In a small window the text above can push it out of sight.
                    ui.scroll_to_rect(response.rect.expand(12.0), None);
                    // The field was drawn before its text was selected.
                    ui.request_repaint();
                }
                state.store(ui.ctx(), id);
            }
            let first = match self.page {
                Page::Home | Page::Password(PasswordPage::Change) => Field::Old,
                Page::Password(PasswordPage::Original | PasswordPage::Remove) => Field::Original,
                Page::Password(PasswordPage::SignIn) => Field::Windows,
                _ => Field::New,
            };
            if field == first {
                let (text, spoken) = if show {
                    ("Hide", "Hide password")
                } else {
                    ("Show", "Show password")
                };
                let button = Button::new(text, Look::Plain)
                    .id("show")
                    .size(SHOW.x, SHOW.y);
                if button.spoken(spoken).show(ui).clicked() {
                    self.typed.show = !show;
                }
            }
            if matches!(field, Field::Again | Field::OriginalAgain) {
                ui.add_space(2.0);
                ui.label(regular("At least 6 characters.", 15.0).color(MUTED));
            }
        });
        enter
    }

    /// Caps Lock is only of interest while a password is typed.
    fn caps(&self, ui: &Ui) -> bool {
        let in_use =
            |field| Some(Id::unique(("password", field as u8))) == ui.memory(|m| m.focused());
        [
            Field::Old,
            Field::New,
            Field::Again,
            Field::Original,
            Field::OriginalAgain,
            Field::Windows,
        ]
        .into_iter()
        .any(in_use)
            && self.backend.caps_lock()
    }

    /// The line under the last field. Its space is always there, so nothing moves.
    pub(super) fn message_line(&mut self, ui: &mut Ui, wait: Option<Duration>) {
        let caps = self.caps(ui);
        let change = self.page != Page::Home;
        let message = self.typed.message.clone();
        let (text, color) = match (wait, message) {
            (Some(left), _) => {
                let left = model::countdown(left);
                (
                    format!("Too many wrong tries. Wait {left}, then try again."),
                    RED,
                )
            }
            (_, Message::Failed(failure)) => return self.failure(ui, &failure),
            (_, Message::Wrong) if caps => ("Wrong password. Caps Lock is on.".into(), RED),
            (_, Message::Wrong) if change => ("The old password is wrong.".into(), RED),
            (_, Message::Wrong) => ("Wrong password. Try again.".into(), RED),
            (_, Message::New(problem)) => (problem.text().into(), RED),
            (_, Message::Empty) if self.page == Page::Password(PasswordPage::SignIn) => {
                ("Type the Windows password.".into(), RED)
            }
            (_, Message::Empty) if self.page == Page::Password(PasswordPage::Remove) => (
                "Type the password, or choose “I do not know it”.".into(),
                RED,
            ),
            (_, Message::Empty) if change => ("Type the old password.".into(), RED),
            (_, Message::Empty) => ("Type the owner password.".into(), INK),
            _ if caps => ("Caps Lock is on.".into(), INK),
            (_, Message::WaitIsOver) => ("You can try again now.".into(), INK),
            _ => (String::new(), INK),
        };
        let is_new = !text.is_empty() && !self.typed.message_was_shown;
        self.typed.message_was_shown = !text.is_empty();
        under_field(ui, change, |ui| {
            if text.starts_with("Caps") {
                let (_, rect) = ui.allocate_space(vec2(18.0, 18.0));
                draw_symbol(ui, State::Problem, rect, INK, Color32::WHITE);
            }
            ui.label(strong(&text, 16.0).color(color));
            if is_new {
                ui.scroll_to_rect(ui.max_rect(), None);
            }
        });
    }

    pub(super) fn failure(&mut self, ui: &mut Ui, failure: &Failure) {
        text_block(ui, strong(&failure.message, 16.0).color(RED));
        if failure.detail.is_some() {
            self.links_and_detail(ui, failure.detail.as_deref(), |_| {});
        }
    }
}

/// A line that starts where the field above it starts.
fn under_field(ui: &mut Ui, has_name: bool, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), 24.0);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        if has_name {
            ui.add_space(NAMES);
        }
        add(ui);
    });
}
