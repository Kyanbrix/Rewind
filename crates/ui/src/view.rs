//! The window's content. `docs/ux.md` says how each screen looks and what it says.

mod password;
mod places;
mod setup;

use crate::{
    look::{
        self, Button, Chip, INK, Look, MARGIN, MUTED, PALE, RED, banner, draw_symbol, heading,
        inside, link, on_baseline, regular, scrolling, strong, text_block, with_footer_buttons,
    },
    model::{self, Action, Failure, Next, PasswordJob, State, StatusResult},
    places::{PlaceId, PlaceJob},
    runner::Backend,
    secret::Secret,
};
use egui::{
    Align, Color32, FontSelection, Id, Key, Label, Layout, Rect, Sense, Stroke, TextWrapMode, Ui,
    UiBuilder, WidgetText, pos2, vec2,
};
use password::PasswordForm;
use places::About;
use rewind_core::status::{DriveMode, Outcome, Protection, Status};
use setup::SetupForm;
use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const FOOTER: f32 = 52.0;
const FOOTER_WITH_BUTTONS: f32 = 64.0;
const TALL_WINDOW: f32 = 520.0;

const SLOW_CHECK: Duration = Duration::from_secs(20);
const SLOW_RESTART: Duration = Duration::from_secs(120);

/// The owner is signed out after this long without use.
const SIGN_OUT_AFTER: Duration = Duration::from_secs(5 * 60);

/// The screen to open with. Anything but `Home` is for demos.
#[derive(Clone, Copy)]
pub enum Start {
    Home,
    More,
    Forgot,
    SignedOut,
    Confirm(Action),
    Password(PasswordPage),
    Run(Action),
    Places,
    ThawFirst,
    Administrator,
    /// Add this folder.
    AddFolder(&'static str, DriveMode),
    /// Add this folder without asking.
    RunAdd(&'static str),
    /// Setup with one folder of each kind.
    SetupFolders(Page),
    /// Try to sign in with this password.
    SignIn(&'static str),
}

/// The screens where a new password is typed twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordPage {
    /// Before setup. The password is sent with the setup command.
    Create,
    Change,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The main screen, or setup or sign in, whichever this PC needs.
    Home,
    More,
    Forgot,
    /// Drives and folders.
    Places,
    /// The first change of a drive or folder has to wait.
    ThawFirst,
    /// Before Windows asks for an administrator.
    Administrator,
    Confirm(Action),
    Password(PasswordPage),
}

enum Event {
    /// With the number of the check, because an answer can come too late to be true.
    Status(u32, StatusResult),
    Progress(String),
    Finished(Action, Result<Outcome, Failure>),
    /// The user said no to the question of Windows.
    Refused,
    /// Whether a new window with administrator rights is open.
    Administrator(Result<bool, Failure>),
    Folder(Option<String>),
    /// The secret is the right password if the result is good.
    Password(PasswordJob, Secret, Result<Outcome, Failure>),
}

/// How much room the state gets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Band {
    Large,
    Small,
    Slim,
}

/// For commands that do not answer themselves.
const RESTARTS: Outcome = Outcome {
    ok: true,
    message: String::new(),
    will_restart: true,
};

struct Running {
    action: Action,
    since: Instant,
    line: Option<String>,
}

enum Notice {
    Done(String),
    /// Refused, because the PC has to restart first.
    RestartFirst(String),
    /// With the state before the action.
    Failed(Action, State, Failure),
}

pub struct App {
    backend: Arc<dyn Backend>,
    wake: Arc<dyn Fn() + Send + Sync>,
    sender: mpsc::Sender<Event>,
    events: mpsc::Receiver<Event>,
    status: Option<StatusResult>,
    check_number: u32,
    checking_since: Option<Instant>,
    checked: Instant,
    page: Page,
    running: Option<Running>,
    restarting: Option<(Action, Instant)>,
    notice: Option<Notice>,
    show_tray_note: bool,
    show_detail: bool,
    close_refused: bool,
    focus_first: bool,
    setup: SetupForm,
    /// The owner password while signed in, for the commands that need it.
    access: Option<Secret>,
    typed: PasswordForm,
    checking_password: bool,
    wait_until: Option<Instant>,
    last_use: Instant,
    was_signed_out: bool,
    /// Why the last change of a drive or folder did not work.
    refused: Option<(About, Failure)>,
    /// A new refusal can be below the visible part of the list.
    scroll_to_refusal: u8,
    /// Waits for a folder from the window of Windows.
    picking: bool,
    /// Waits for the owner to answer Windows.
    opening: bool,
    /// Chosen in the window that this one replaces. Asked about after signing in.
    pub folder_to_add: Option<String>,
    /// A new window with administrator rights replaces this one.
    pub is_replaced: bool,
}

impl App {
    /// `wake` is called from other threads when there is something new to draw.
    /// `access` is only given by demos. The real window starts without it.
    pub fn new(
        backend: Arc<dyn Backend>,
        wake: Arc<dyn Fn() + Send + Sync>,
        start: Start,
        access: Option<Secret>,
    ) -> Self {
        let (sender, events) = mpsc::channel();
        let show_tray_note = backend.tray_note_wanted();
        let mut app = Self {
            backend,
            wake,
            sender,
            events,
            status: None,
            check_number: 0,
            checking_since: None,
            checked: Instant::now(),
            folder_to_add: None,
            refused: None,
            scroll_to_refusal: 0,
            picking: false,
            opening: false,
            is_replaced: false,
            page: match start {
                Start::Places if access.is_some() => Page::Places,
                Start::AddFolder(_, mode) => Page::Confirm(Action::Place(PlaceJob::Add(mode))),
                Start::SetupFolders(page) => page,
                Start::ThawFirst => Page::ThawFirst,
                Start::Administrator => Page::Administrator,
                Start::More => Page::More,
                Start::Forgot => Page::Forgot,
                Start::Confirm(action) => Page::Confirm(action),
                Start::Password(page) => Page::Password(page),
                Start::Home
                | Start::Places
                | Start::SignedOut
                | Start::Run(_)
                | Start::RunAdd(_)
                | Start::SignIn(_) => Page::Home,
            },
            running: None,
            restarting: None,
            notice: None,
            show_tray_note,
            show_detail: false,
            close_refused: false,
            focus_first: true,
            setup: SetupForm::default(),
            access,
            typed: PasswordForm::default(),
            checking_password: false,
            wait_until: None,
            last_use: Instant::now(),
            was_signed_out: matches!(start, Start::SignedOut),
        };
        app.check();
        match start {
            Start::Run(action) => app.run(action),
            Start::Administrator => app.setup.added = r"D:\School computers".into(),
            Start::AddFolder(path, _) => app.setup.added = path.into(),
            Start::RunAdd(path) => {
                app.setup.added = path.into();
                app.run(Action::Place(PlaceJob::Add(DriveMode::AlwaysThawed)));
            }
            Start::SetupFolders(_) => app.setup = SetupForm::demo(),
            Start::SignIn(password) => {
                app.typed.old = password.into();
                app.send_password(PasswordJob::Check);
            }
            _ => {}
        }
        app
    }

    /// Closing now would cut `rewind.exe` off from its output halfway through its work.
    pub fn may_close(&mut self) -> bool {
        self.close_refused = self.running.is_some();
        !self.close_refused
    }

    fn work(&self, job: impl FnOnce(&dyn Backend, &dyn Fn(Event)) + Send + 'static) {
        let (backend, sender) = (self.backend.clone(), self.sender.clone());
        let wake = self.wake.clone();
        thread::spawn(move || {
            job(&*backend, &|event| {
                let _ = sender.send(event);
                wake();
            });
        });
    }

    fn check(&mut self) {
        if self.checking_since.is_none() {
            self.checking_since = Some(Instant::now());
            self.check_number += 1;
            let number = self.check_number;
            self.work(move |backend, send| send(Event::Status(number, backend.status())));
        }
    }

    /// Forgets the state and any check that is still going on.
    fn check_anew(&mut self) {
        self.status = None;
        self.checking_since = None;
        self.check();
    }

    fn run(&mut self, action: Action) {
        let password = match (action, &self.access) {
            (Action::Setup, _) => self.typed.new.copy(),
            (Action::Rescue | Action::Restart, _) => Secret::default(),
            (_, Some(password)) => password.copy(),
            (_, None) => return self.open(Page::Home),
        };
        let args = action.args(&self.setup.choices());
        self.running = Some(Running {
            action,
            since: Instant::now(),
            line: None,
        });
        self.notice = None;
        self.show_detail = false;
        self.page = Page::Home;
        self.work(move |backend, send| {
            let result = match args {
                Some(args) if action == Action::Rescue => {
                    match backend.run_as_administrator(&args) {
                        Ok(true) => Ok(RESTARTS),
                        Ok(false) => return send(Event::Refused),
                        Err(failure) => Err(failure),
                    }
                }
                Some(args) => backend.run(&args, &[password], &mut |line| {
                    send(Event::Progress(line));
                }),
                None => backend.restart().map(|()| RESTARTS),
            };
            send(Event::Finished(action, result));
        });
    }

    fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Status(number, status) if number == self.check_number => {
                    self.set_status(status);
                }
                Event::Status(..) => {}
                Event::Progress(line) => {
                    if let Some(running) = &mut self.running {
                        running.line = Some(line);
                    }
                }
                Event::Finished(action, result) => self.finished(action, result),
                Event::Refused => {
                    self.running = None;
                    self.close_refused = false;
                    self.open(Page::Forgot);
                }
                Event::Password(job, right, result) => self.password_answer(job, right, result),
                Event::Folder(folder) => self.picked(folder),
                Event::Administrator(result) => {
                    self.opening = false;
                    match result {
                        Ok(opened) => self.is_replaced = opened,
                        Err(failure) if self.page == Page::Home => {
                            self.typed.message = password::Message::Failed(failure);
                        }
                        Err(failure) => {
                            self.refuse(About::Path(String::new()), failure);
                        }
                    }
                }
            }
        }
    }

    fn set_status(&mut self, status: StatusResult) {
        let was_known = matches!(self.status, Some(Ok(_)));
        self.checking_since = None;
        self.checked = Instant::now();
        if matches!(&status, Ok(status) if !model::needs_password(status)) {
            self.access = None;
        }
        self.status = Some(status);
        if !self.allowed(self.page) {
            self.open(Page::Home);
        } else if !was_known {
            // The page that was shown before had nothing to type in.
            self.focus_first = true;
        }
    }

    fn finished(&mut self, action: Action, result: Result<Outcome, Failure>) {
        self.running = None;
        self.close_refused = false;
        self.last_use = Instant::now();
        if let Action::Place(job) = action
            && !matches!(&result, Ok(done) if done.will_restart)
        {
            return self.place_changed(job, result);
        }
        let before = self.state();
        if action == Action::Setup && result.is_ok() {
            self.access = Some(self.typed.new.copy());
            self.typed = PasswordForm::default();
        }
        match result {
            Ok(done) if done.will_restart => {
                self.restarting = Some((action, Instant::now()));
                return;
            }
            Ok(done) => self.notice = Some(Notice::Done(done.message)),
            Err(failure) if model::must_restart_first(action, &failure) => {
                self.notice = Some(Notice::RestartFirst(failure.message));
            }
            Err(mut failure) => {
                if action == Action::Setup {
                    let (words, size) = model::setup_refusal(&failure.message);
                    failure.message = words;
                    if let Some(size) = size {
                        self.setup.choose_size(size);
                    }
                }
                self.notice = Some(Notice::Failed(action, before, failure));
            }
        }
        if action == Action::Rescue {
            self.open(Page::Forgot);
        }
        self.check_anew();
    }

    /// The page stays open, and the answer is shown there.
    fn place_changed(&mut self, job: PlaceJob, result: Result<Outcome, Failure>) {
        self.open(Page::Places);
        match result {
            Ok(_) => {
                // Some work goes on after the command. The list says how far it is.
                self.refused = None;
            }
            Err(failure) => {
                let about = match job {
                    PlaceJob::Set(id, _) | PlaceJob::Clean(id) => About::Place(id),
                    PlaceJob::Forget(id) => About::Place(PlaceId::Folder(id)),
                    PlaceJob::DeleteCopy(id) => About::Copy(id),
                    PlaceJob::Add(_) => About::Path(self.setup.added.clone()),
                };
                self.refuse(about, failure);
            }
        }
        // The list stays visible meanwhile. An older check that still runs is ignored.
        self.checking_since = None;
        self.check();
    }

    fn open(&mut self, page: Page) {
        if !matches!(page, Page::Confirm(_)) && page != Page::Password(PasswordPage::Create) {
            self.typed = PasswordForm::default();
        }
        self.typed.show = false;
        self.show_detail = false;
        self.page = page;
        self.focus_first = true;
    }

    fn close_page(&mut self) {
        if matches!(self.page, Page::Forgot | Page::Places) {
            (self.notice, self.refused) = (None, None);
        }
        if self.page == Page::Administrator {
            self.refused = None;
        }
        self.open(match self.page {
            Page::Confirm(Action::Setup) => Page::Password(PasswordPage::Create),
            Page::Confirm(Action::Rescue) => Page::Forgot,
            Page::Confirm(Action::Place(_)) | Page::ThawFirst | Page::Administrator => Page::Places,
            Page::Confirm(action) if !self.on_home(action) => Page::More,
            _ => Page::Home,
        });
    }

    fn on_home(&self, action: Action) -> bool {
        self.known()
            .is_some_and(|status| model::offered(status).contains(&action))
    }

    fn known(&self) -> Option<&Status> {
        self.status.as_ref()?.as_ref().ok()
    }

    /// The state is visible to everyone, but nothing can be done without the password.
    fn allowed(&self, page: Page) -> bool {
        let is = |protection| self.known().is_some_and(|s| s.protection == protection);
        match page {
            Page::Home => true,
            Page::Forgot | Page::Confirm(Action::Rescue) => self.access.is_none(),
            Page::Confirm(Action::Setup) | Page::Password(PasswordPage::Create) => {
                is(Protection::NotInstalled)
            }
            // Windows lets everybody restart the PC too.
            Page::Confirm(Action::Restart) if self.state() == State::Unprotected => true,
            Page::Password(PasswordPage::Reset) => self.known().is_some_and(model::is_original),
            Page::Places | Page::ThawFirst | Page::Administrator => {
                let known = [
                    Protection::Frozen,
                    Protection::Thawed,
                    Protection::Original,
                    Protection::Problem,
                ];
                self.access.is_some() && known.into_iter().any(is)
            }
            Page::More | Page::Confirm(_) | Page::Password(PasswordPage::Change) => {
                self.access.is_some() && self.known().is_some()
            }
        }
    }

    fn state(&self) -> State {
        if self.restarting.is_some() {
            return State::Restarting;
        }
        State::now(self.status.as_ref(), self.backend.uptime())
    }

    /// What the strip shows. `None` while nothing is known.
    fn next(&self) -> Option<Next> {
        let status = self.known()?;
        if self.state() == State::GettingReady {
            return None;
        }
        let action = match (&self.running, self.restarting, self.page) {
            (Some(running), ..) => running.action,
            (None, Some((action, _)), _) => action,
            (None, None, Page::Confirm(action)) => action,
            _ => return Some(model::after_restart(status)),
        };
        Some(action.after(status))
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.receive();
        self.sign_out_when_unused(ui);
        let idle = self.running.is_none() && self.restarting.is_none();
        if idle {
            let (escape, refresh) =
                ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::F5)));
            if escape && self.page != Page::Home {
                self.close_page();
            }
            let left = self
                .state()
                .recheck()
                .saturating_sub(self.checked.elapsed());
            if refresh || left.is_zero() {
                self.check();
            } else {
                ui.request_repaint_after(left);
            }
        }

        // Opened again from the tray icon: the owner can type at once.
        let focused = |event: &egui::Event| matches!(event, egui::Event::WindowFocused(true));
        if self.access.is_none() && ui.input(|i| i.events.iter().any(focused)) {
            self.focus_first = true;
        }

        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, Color32::WHITE);
        let is_setup = self
            .known()
            .is_some_and(|s| s.protection == Protection::NotInstalled);
        let is_tall = full.height() >= TALL_WINDOW;
        let is_main = self.restarting.is_some()
            || (self.page == Page::Home && self.running.is_none() && !is_setup);
        let band = match (is_main, is_tall) {
            (true, true) => Band::Large,
            (false, false) => Band::Slim,
            // The first step of setup is the longest page.
            _ if is_setup && self.page == Page::Home && self.running.is_none() => Band::Slim,
            _ => Band::Small,
        };
        let mut page = full;
        page.min.y = self.band(ui, full, band);

        if self.running.is_some() {
            return scrolling(ui, page, |ui| self.running_screen(ui));
        }
        if let Some((action, since)) = self.restarting {
            return scrolling(ui, page, |ui| self.restarting_screen(ui, action, since));
        }
        let has_buttons = self.page != Page::Home || is_setup;
        let height = if has_buttons {
            FOOTER_WITH_BUTTONS
        } else {
            FOOTER
        };
        let footer;
        (page, footer) = page.split_top_bottom_at_y(page.bottom() - height);
        match (self.status.clone(), self.page) {
            (Some(Ok(status)), Page::More) => self.more_screen(ui, page, footer, &status),
            (Some(Ok(status)), Page::Places) => self.places_screen(ui, page, footer, &status),
            (Some(Ok(status)), Page::ThawFirst) => {
                self.thaw_first_screen(ui, page, footer, &status);
            }
            (Some(Ok(_)), Page::Administrator) => self.administrator_screen(ui, page, footer),
            (Some(Ok(status)), Page::Confirm(action)) => {
                self.confirm_screen(ui, page, footer, &status, action);
            }
            (Some(Ok(_)), Page::Password(kind)) => self.new_password_screen(ui, page, footer, kind),
            (Some(Ok(_)), Page::Forgot) => self.forgot_screen(ui, page, footer),
            (status, _) => self.home_screen(ui, page, status),
        }
        self.footer(ui, footer);
    }

    // The state

    /// Returns where the page below it starts.
    fn band(&self, ui: &mut Ui, full: Rect, band: Band) -> f32 {
        let state = self.state();
        let (color, ink) = look::colors(state);
        let (height, symbol, left, stripes) = match band {
            Band::Large => (176.0, 120.0, 172.0, 14.0),
            Band::Small => (124.0, 84.0, 136.0, 14.0),
            Band::Slim => (64.0, 40.0, 84.0, 8.0),
        };
        let area = Rect::from_min_size(full.min, vec2(full.width(), height));
        ui.painter().rect_filled(area, 0, color);
        let mut free = height;
        if state == State::Thawed {
            free -= stripes;
            look::stripes(
                ui,
                Rect::from_min_max(pos2(area.left(), area.top() + free), area.max),
            );
        }
        let corner = pos2(area.left() + MARGIN, area.top() + (free - symbol) / 2.0);
        draw_symbol(
            ui,
            state,
            Rect::from_min_size(corner, vec2(symbol, symbol)),
            ink,
            color,
        );
        let at = |y: f32| pos2(area.left() + left, area.top() + y);
        let width = area.width() - left - MARGIN;
        match band {
            Band::Large => {
                on_baseline(ui, "THIS PC", 16.0, at(34.0), width, ink);
                on_baseline(ui, state.word(), 84.0, at(106.0), width, ink);
                on_baseline(ui, state.line(), 20.0, at(138.0), width, ink);
            }
            Band::Small => {
                on_baseline(ui, state.word(), 64.0, at(60.0), width, ink);
                on_baseline(ui, state.line(), 18.0, at(92.0), width, ink);
            }
            Band::Slim => {
                let y = area.top() + free / 2.0 + 14.0;
                let word = on_baseline(ui, state.word(), 40.0, at(y - area.top()), width, ink);
                let line = lay_out(
                    ui,
                    regular(state.line(), 16.0).color(ink),
                    width - word - 16.0,
                );
                let top = y - look::baseline(&line);
                ui.painter()
                    .galley(pos2(area.left() + left + word + 16.0, top), line, ink);
            }
        }

        let next = self.next();
        let mut spoken = format!("This PC is {}.", state.word());
        if let Some((next, _)) = next {
            spoken += &format!(" After restart: {}.", next.word());
        }
        ui.interact(area, Id::unique("band"), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
        next.map_or(area.bottom(), |next| strip(ui, full, area.bottom(), next))
    }

    fn footer(&mut self, ui: &mut Ui, area: Rect) {
        let home = self.page == Page::Home;
        let status = self.known();
        let known = status.is_some();
        // In the original Windows there is a button that sets a new one.
        let may_forget = status.is_some_and(|s| s.password_set && !model::is_original(s));
        let is_waiting = matches!(self.state(), State::Saving | State::GettingReady);
        let is_setup = status.is_some_and(|s| s.protection == Protection::NotInstalled);
        let signed_in = self.access.is_some();
        let line = Stroke::new(1.0, Color32::from_rgb(0xC5, 0xD2, 0xDC));
        ui.painter().hline(area.x_range(), area.top(), line);

        let row = area.shrink2(vec2(MARGIN, 4.0));
        let layout = Layout::left_to_right(Align::Center);
        let mut left = ui.new_child(UiBuilder::new().max_rect(row).layout(layout));
        left.spacing_mut().item_spacing.x = MARGIN;
        // The page itself has this button while nothing is known.
        if home && known {
            let checking = self.checking_since.is_some();
            let text = if checking {
                "Checking…"
            } else {
                "Check again"
            };
            if Button::new(text, Look::Link)
                .id("check")
                .show(&mut left)
                .clicked()
            {
                self.check();
            }
            if signed_in && !is_waiting && link(&mut left, "More options") {
                self.open(Page::More);
            }
        }
        let layout = Layout::right_to_left(Align::Center);
        let mut right = ui.new_child(UiBuilder::new().max_rect(row).layout(layout));
        if signed_in {
            if link(&mut right, "Sign out of Rewind") {
                self.sign_out();
            }
        } else if home && is_setup {
            let next = Button::new("Next", Look::Main)
                .size(140.0, 46.0)
                .show(&mut right);
            if next.clicked() {
                self.finish_first_step();
            }
        } else if home && may_forget && link(&mut right, "Forgot password?") {
            self.open(Page::Forgot);
        }
    }

    // Screens

    fn home_screen(&mut self, ui: &mut Ui, area: Rect, status: Option<StatusResult>) {
        match status {
            None => scrolling(ui, area, |ui| {
                heading(ui, "Checking this PC…");
                self.slow_check(ui);
            }),
            Some(Err(failure)) => scrolling(ui, area, |ui| {
                heading(ui, &failure.message);
                ui.add_space(8.0);
                let checking = self.checking_since.is_some();
                let text = if checking {
                    "Checking…"
                } else {
                    "Check again"
                };
                let again = Button::new(text, Look::Main)
                    .id("check")
                    .size(280.0, 54.0)
                    .font(20.0);
                let again = again.show(ui);
                if self.take_focus() {
                    again.request_focus();
                }
                if again.clicked() {
                    self.check();
                }
                ui.add_space(8.0);
                self.links_and_detail(ui, failure.detail.as_deref(), |_| {});
            }),
            Some(Ok(status)) if status.protection == Protection::NotInstalled => {
                scrolling(ui, area, |ui| {
                    self.notice(ui);
                    self.setup_form(ui, &status);
                });
            }
            Some(Ok(status))
                if self.access.is_none()
                    && self.state() == State::Unprotected
                    && !self.backend.is_administrator() =>
            {
                scrolling(ui, area, |ui| self.unprotected_screen(ui, &status));
            }
            Some(Ok(status)) if self.access.is_none() => self.sign_in_screen(ui, area, &status),
            Some(Ok(status)) => scrolling(ui, area, |ui| {
                self.notice(ui);
                self.main_screen(ui, &status);
            }),
        }
    }

    /// For everybody who uses this PC, so nothing is asked first.
    fn unprotected_screen(&mut self, ui: &mut Ui, status: &Status) {
        self.notice(ui);
        let text = status.problem.as_deref();
        let text = text.unwrap_or_else(|| model::heading(status));
        banner(ui, RED, |ui| text_block(ui, strong(text, 17.0)));
        ui.add_space(8.0);
        if row(ui, Action::Restart, status.protection, true) {
            self.open(Page::Confirm(Action::Restart));
        }
        let text = "Use this if the warning comes back after a restart. Windows asks for an \
                    administrator, then Rewind asks for the owner password.";
        if row_with(ui, Action::Repair.label(), text, None, false).clicked() {
            self.open_as_administrator(None);
        }
        if matches!(self.typed.message, password::Message::Failed(_)) {
            self.message_line(ui, None);
        }
    }

    fn main_screen(&mut self, ui: &mut Ui, status: &Status) {
        if self.state() == State::GettingReady {
            return heading(ui, "Rewind is getting ready. Please wait.");
        }
        match &status.problem {
            Some(problem) => banner(ui, RED, |ui| text_block(ui, strong(problem, 17.0))),
            None => heading(ui, model::heading(status)),
        }
        // Not red, because the PC is still protected.
        if let Some(warning) = &status.warning {
            ui.add_space(6.0);
            banner(ui, INK, |ui| {
                text_block(ui, strong("Do this soon", 17.0));
                text_block(ui, regular(warning, 16.0));
            });
        }
        ui.add_space(8.0);
        if status.protection == Protection::Finishing {
            text_block(
                ui,
                regular(
                    "The PC restarts by itself, maybe more than once. When you see FROZEN, \
                     customers can use it.",
                    16.0,
                ),
            );
        }
        for (index, action) in model::offered(status).into_iter().enumerate() {
            let used = if model::is_too_full(status) && action == Action::Restart {
                let text = "Only after you have made room.";
                row_with(ui, action.label(), text, None, false).clicked()
            } else {
                let main = index == 0 && !model::is_too_full(status);
                row(ui, action, status.protection, main)
            };
            if used {
                self.open(Page::Confirm(action));
            }
        }
        if status.protection != Protection::Finishing {
            let text = crate::places::summary(status);
            if row_with(ui, "Drives and folders", &text, None, false).clicked() {
                self.notice = None;
                self.open(Page::Places);
            }
        }
        if self.state() == State::Problem && !model::is_too_full(status) {
            ui.add_space(6.0);
            text_block(
                ui,
                regular(
                    "Still a problem after a restart? Choose More options, then “Start the \
                     original Windows”, and use “Repair Rewind” there.",
                    16.0,
                ),
            );
        }
        if status.protection == Protection::Thawed && self.show_tray_note {
            ui.add_space(8.0);
            let mut close = false;
            banner(ui, INK, |ui| {
                let text = "To always see the state by the clock, drag the Rewind icon out of the \
                            ^ menu. Then freeze this PC.";
                text_block(ui, regular(text, 16.0));
                close = link(ui, "Close this message");
            });
            if close {
                self.show_tray_note = false;
                self.backend.tray_note_seen();
            }
        }
    }

    fn more_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect, status: &Status) {
        let mut next = None;
        let mut back = false;
        let first = self.take_focus();
        let content = |ui: &mut Ui| {
            heading(ui, "More options");
            ui.add_space(8.0);
            let change = row_with(
                ui,
                "Change password",
                "Change the owner password.",
                None,
                false,
            );
            if first {
                change.request_focus();
            }
            if change.clicked() {
                next = Some(Page::Password(PasswordPage::Change));
            }
            for &action in model::more_actions(status) {
                if row(ui, action, status.protection, false) {
                    next = Some(Page::Confirm(action));
                }
            }
            ui.add_space(10.0);
            text_block(ui, strong("About this PC", 17.0));
            let secure_boot = match status.secure_boot {
                Some(true) => "on",
                Some(false) => "off",
                None => "unknown",
            };
            let updates = match model::saved_updates(status) {
                1 => "1 saved update".to_owned(),
                n => format!("{n} saved updates"),
            };
            let windows = status.windows.split(" (build").next().unwrap_or_default();
            let about = format!(
                "{windows} · Secure Boot {secure_boot} · {} GB free · {updates}",
                status.free_gb
            );
            text_block(ui, regular(&about, 16.0));
        };
        with_footer_buttons(ui, area, footer, content, |ui| {
            back = Button::new("Back", Look::Plain)
                .size(110.0, 46.0)
                .show(ui)
                .clicked();
        });
        if back {
            self.close_page();
        } else if let Some(page) = next {
            self.open(page);
        }
    }

    fn confirm_screen(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        footer: Rect,
        status: &Status,
        action: Action,
    ) {
        let Some(ask) = action.confirmation(status, &self.setup.added) else {
            return self.close_page();
        };
        let setup = &self.setup;
        let content = |ui: &mut Ui| {
            text_block(ui, strong(&ask.title, 25.0));
            ui.add_space(6.0);
            if let Some(lost) = &ask.lost {
                banner(ui, RED, |ui| {
                    text_block(ui, strong("This will be lost", 17.0).color(RED));
                    text_block(ui, regular(lost, 17.0));
                });
                ui.add_space(8.0);
            }
            text_block(ui, regular(&ask.then, 17.0));
            if action == Action::Setup {
                setup.repeat_choices(ui, &status.drives);
            }
            ui.add_space(8.0);
        };
        let mut answer = None;
        let first = std::mem::take(&mut self.focus_first);
        with_footer_buttons(ui, area, footer, content, |ui| {
            let cancel = Button::new("Cancel", Look::Plain)
                .size(130.0, 46.0)
                .show(ui);
            if first {
                cancel.request_focus();
            }
            if cancel.clicked() {
                answer = Some(false);
            }
            let look = if action.cannot_undo() {
                Look::Danger
            } else {
                Look::Main
            };
            if Button::new(ask.confirm, look)
                .size(160.0, 46.0)
                .show(ui)
                .clicked()
            {
                answer = Some(true);
            }
        });
        match answer {
            Some(true) => self.run(action),
            Some(false) => self.close_page(),
            None => {}
        }
    }

    fn running_screen(&self, ui: &mut Ui) {
        let Some(running) = &self.running else { return };
        text_block(ui, strong(running.action.running_title(), 25.0));
        ui.add_space(10.0);

        // Moves in steps, four times a second, so weak PCs have almost nothing to draw.
        const BLOCKS: u32 = 16;
        let step = (running.since.elapsed().as_millis() / 250) as u32 % BLOCKS;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
        let width = (rect.width() + 4.0) / BLOCKS as f32;
        for block in 0..BLOCKS {
            let lit = (step + BLOCKS - block) % BLOCKS < 3;
            let min = pos2(rect.left() + block as f32 * width, rect.top());
            let block = Rect::from_min_size(min, vec2(width - 4.0, rect.height()));
            ui.painter()
                .rect_filled(block, 0, if lit { INK } else { PALE });
        }
        ui.request_repaint_after(Duration::from_millis(250));

        ui.add_space(8.0);
        if let Some(line) = &running.line {
            text_block(ui, strong(line, 17.0));
        }
        let time = model::elapsed(running.since.elapsed().as_secs());
        text_block(
            ui,
            regular(&format!("Working for {time}"), 16.0).color(MUTED),
        );
        ui.add_space(10.0);
        if self.close_refused {
            let text = "Rewind is still working. You can close this window when it is done.";
            banner(ui, INK, |ui| text_block(ui, strong(text, 17.0)));
            ui.add_space(6.0);
        }
        text_block(
            ui,
            regular("Do not switch off this PC. Keep this window open.", 17.0),
        );
    }

    fn restarting_screen(&mut self, ui: &mut Ui, action: Action, since: Instant) {
        let slow = since.elapsed() >= SLOW_RESTART;
        if !slow {
            ui.request_repaint_after(SLOW_RESTART.saturating_sub(since.elapsed()));
            heading(ui, "This PC restarts now.");
            let then = match action {
                Action::Freeze => "When you see FROZEN, customers can use it.",
                Action::Thaw => {
                    "When you see THAWED, install and update what you need. Then open Rewind and \
                     choose Freeze PC."
                }
                _ => return,
            };
            return text_block(ui, regular(then, 17.0));
        }
        heading(ui, "The PC has not restarted yet.");
        let text = "Close all programs, then restart it from the Start menu.";
        text_block(ui, regular(text, 17.0));
        ui.add_space(10.0);
        if Button::new("Check again", Look::Plain)
            .size(160.0, 43.0)
            .show(ui)
            .clicked()
        {
            self.restarting = None;
            self.last_use = Instant::now();
            self.check_anew();
        }
    }

    // Parts

    fn take_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus_first)
    }

    fn notice(&mut self, ui: &mut Ui) {
        let Some(notice) = self.notice.take() else {
            return;
        };
        let (mut close, mut restart) = (false, false);
        let color = if matches!(notice, Notice::Failed(..)) {
            RED
        } else {
            INK
        };
        let now = self.state();
        banner(ui, color, |ui| {
            let detail = match &notice {
                Notice::Done(message) => {
                    text_block(ui, strong("Done.", 17.0));
                    text_block(ui, regular(message, 16.0));
                    None
                }
                Notice::RestartFirst(message) => {
                    text_block(ui, strong("Restart this PC first", 17.0));
                    text_block(ui, regular(message, 16.0));
                    let button = Button::new("Restart PC", Look::Main).id("restart first");
                    restart = button.show(ui).clicked();
                    None
                }
                Notice::Failed(action, before, failure) => {
                    let title = format!("“{}” did not work.", action.label());
                    text_block(ui, strong(&title, 17.0).color(RED));
                    text_block(ui, regular(&failure.message, 16.0));
                    if matches!(now, State::Frozen | State::Thawed) {
                        let still = if now == *before { "still " } else { "" };
                        let text = format!("This PC is {still}{}.", now.word());
                        text_block(ui, strong(&text, 17.0));
                    }
                    failure.detail.as_deref()
                }
            };
            self.links_and_detail(ui, detail, |ui| close = link(ui, "Close this message"));
        });
        ui.add_space(14.0);
        if restart {
            self.open(Page::Confirm(Action::Restart));
        } else if !close {
            self.notice = Some(notice);
        }
    }

    /// A link that opens the technical detail, with other links after it.
    fn links_and_detail(
        &mut self,
        ui: &mut Ui,
        detail: Option<&str>,
        others: impl FnOnce(&mut Ui),
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            if detail.is_some() {
                let text = if self.show_detail {
                    "Hide details"
                } else {
                    "Show details for support"
                };
                if Button::new(text, Look::Link)
                    .id("details")
                    .show(ui)
                    .clicked()
                {
                    self.show_detail = !self.show_detail;
                }
            }
            others(ui);
        });
        if let Some(detail) = detail
            && self.show_detail
        {
            text_block(ui, regular(detail, 14.0).color(MUTED));
        }
    }

    fn slow_check(&self, ui: &mut Ui) {
        let Some(since) = self.checking_since else {
            return;
        };
        ui.request_repaint_after(Duration::from_secs(1));
        if since.elapsed() >= SLOW_CHECK {
            ui.add_space(6.0);
            let time = model::elapsed(since.elapsed().as_secs());
            let text = format!(
                "This takes longer than normal ({time}). If nothing changes, restart the PC."
            );
            text_block(ui, regular(&text, 16.0));
        }
    }
}

/// "After restart", the chip and what happens. Returns its lower edge.
fn strip(ui: &Ui, full: Rect, top: f32, (state, sentence): Next) -> f32 {
    const HEIGHT: f32 = 48.0;
    let painter = ui.painter();
    let chip = Chip::new(ui, state, state.word());
    let chip_left = full.left() + 136.0;
    let left = chip_left + chip.width() + 14.0;
    let text = lay_out(ui, regular(sentence, 16.0), full.right() - MARGIN - left);
    let height = HEIGHT.max(text.size().y + 14.0);
    let strip = Rect::from_min_size(pos2(full.left(), top), vec2(full.width(), height));
    painter.rect_filled(strip, 0, PALE);
    let middle = strip.center().y;
    let label = painter.layout_no_wrap(
        "After restart".into(),
        egui::FontId::proportional(16.0),
        MUTED,
    );
    let label_at = pos2(full.left() + MARGIN, middle - label.size().y / 2.0);
    painter.galley(label_at, label, MUTED);
    chip.paint(ui, chip_left, middle);
    painter.galley(pos2(left, middle - text.size().y / 2.0), text, INK);
    strip.bottom()
}

fn lay_out(ui: &Ui, text: egui::RichText, width: f32) -> Arc<egui::Galley> {
    WidgetText::from(text).into_galley(ui, Some(TextWrapMode::Wrap), width, FontSelection::Default)
}

/// A wide button with a text beside it.
fn row(ui: &mut Ui, action: Action, now: Protection, main: bool) -> bool {
    let symbol = match action {
        Action::Thaw => Some(State::Thawed),
        Action::Freeze => Some(State::Frozen),
        _ => None,
    };
    row_with(ui, action.label(), action.description(now), symbol, main).clicked()
}

fn row_with(
    ui: &mut Ui,
    label: &str,
    description: &str,
    symbol: Option<State>,
    main: bool,
) -> egui::Response {
    const BUTTON: f32 = 280.0;
    const GAP: f32 = 20.0;
    let (look, height, font): (_, f32, _) = if main {
        (Look::Main, 54.0, 20.0)
    } else {
        (Look::Plain, 43.0, 17.0)
    };
    let width = ui.available_width() - BUTTON - GAP;
    let text = lay_out(ui, regular(description, 16.0), width);
    let size = vec2(BUTTON + GAP + width, height.max(text.size().y));
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let middle = area.center().y;
    let button = Rect::from_min_size(
        pos2(area.left(), middle - height / 2.0),
        vec2(BUTTON, height),
    );
    let response = inside(ui, button, |ui| {
        Button::new(label, look)
            .size(BUTTON, height)
            .font(font)
            .symbol(symbol)
            .show(ui)
    });
    let text_at = pos2(area.left() + BUTTON + GAP, middle - text.size().y / 2.0);
    inside(ui, Rect::from_min_size(text_at, text.size()), |ui| {
        ui.add(Label::new(text))
    });
    ui.add_space(8.0);
    response
}

#[cfg(test)]
mod tests;
