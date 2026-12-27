use super::{password::Message, *};
use crate::demo;
use egui::{Event as Input, Modifiers, RawInput};

struct Window {
    app: App,
    context: egui::Context,
    /// When the last frame wanted to be drawn again.
    delay: Duration,
    size: egui::Vec2,
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl Window {
    fn open(name: &str) -> Self {
        let (demo, start) = demo::scene(name).unwrap();
        let access = demo.access();
        Self::with(demo, start, access)
    }

    fn with(backend: impl Backend + 'static, start: Start, access: Option<Secret>) -> Self {
        let context = egui::Context::default();
        look::style(&context);
        let app = App::new(Arc::new(backend), Arc::new(|| {}), start, access);
        let mut window = Self {
            app,
            context,
            delay: Duration::ZERO,
            size: vec2(880.0, 580.0),
            shapes: Vec::new(),
        };
        window.until(|app| app.status.is_some() || app.running.is_some());
        window.frame(vec![]);
        window
    }

    fn frame(&mut self, events: Vec<Input>) {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), self.size);
        let mut input = RawInput {
            screen_rect: Some(screen),
            focused: true,
            events,
            ..Default::default()
        };
        self.app.ignore_early_clicks(&mut input);
        let mut output = self.context.run_ui(input, |ui| self.app.show(ui));
        self.delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        self.shapes = output.shapes;
        output.textures_delta.set.clear();
        output.textures_delta.free.clear();
    }

    /// Whether the whole text is inside the visible part of the page.
    fn shows(&self, text: &str) -> bool {
        self.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(shown) => {
                shown.galley.text().contains(text)
                    && shape.clip_rect.contains_rect(shown.visual_bounding_rect())
            }
            _ => false,
        })
    }

    /// The middle of a button or link with this text.
    fn find(&self, text: &str) -> egui::Pos2 {
        let found = self
            .shapes
            .iter()
            .rev()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shown) if shown.galley.text() == text => {
                    Some(shown.visual_bounding_rect().center())
                }
                _ => None,
            });
        found.unwrap_or_else(|| panic!("{text} is not shown"))
    }

    /// The same, but the one nearest to the top. The footer can have a link with the same text.
    fn find_first(&self, text: &str) -> egui::Pos2 {
        let places = self.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(shown) if shown.galley.text() == text => {
                Some(shown.visual_bounding_rect().center())
            }
            _ => None,
        });
        places
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or_else(|| panic!("{text} is not shown"))
    }

    fn click(&mut self, at: egui::Pos2) {
        for pressed in [true, false] {
            self.frame(vec![
                Input::PointerMoved(at),
                Input::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        self.frame(vec![]);
    }

    /// Draws as long as the real window would do it without any input, then once more. The
    /// picture must not change any more, or the real window shows an old one.
    fn is_up_to_date(&mut self) -> bool {
        for _ in 0..100 {
            if self.delay > Duration::from_millis(100) {
                break;
            }
            self.frame(vec![]);
        }
        let shown = std::mem::take(&mut self.shapes);
        self.frame(vec![]);
        shown == self.shapes
    }

    /// As if the page has been there for a while.
    fn wait(&mut self) {
        self.frame(vec![]);
        self.app.seen.1 = long_ago();
    }

    fn until(&mut self, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "nothing happened"
            );
            thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }

    fn press(&mut self, key: Key) {
        self.frame(vec![Input::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        self.frame(vec![]);
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![Input::Text(text.into())]);
    }
}

fn long_ago() -> Instant {
    Instant::now()
        .checked_sub(SIGN_OUT_AFTER)
        .expect("the PC has run for 5 minutes")
}

#[test]
fn closing_is_refused_only_while_a_command_runs() {
    assert!(Window::open("frozen").app.may_close());
    assert!(!Window::open("running").app.may_close());
}

#[test]
fn the_right_password_signs_in() {
    let mut window = Window::open("signin-frozen");
    window.type_text("123456");
    window.press(Key::Enter);
    window.until(|app| app.access.is_some());
    assert!(window.app.typed.old.is_empty());
}

#[test]
fn a_wrong_password_is_replaced_by_typing_again() {
    let mut window = Window::open("signin-frozen");
    window.type_text("12345");
    window.press(Key::Enter);
    window.until(|app| app.typed.message == Message::Wrong);
    assert!(window.app.access.is_none());
    window.frame(vec![]);
    window.type_text("7");
    assert_eq!(window.app.typed.old.as_str(), "7");
    assert_eq!(window.app.typed.message, Message::None);
}

#[test]
fn an_empty_password_is_not_a_try() {
    let mut window = Window::open("signin-frozen");
    window.press(Key::Enter);
    assert_eq!(window.app.typed.message, Message::Empty);
    assert!(!window.app.checking_password);
}

#[test]
fn nothing_is_tried_during_the_wait() {
    let mut window = Window::open("signin-wait");
    window.until(|app| app.wait_until.is_some());
    assert!(window.app.typed.old.is_empty());
    window.frame(vec![]);
    window.type_text("123456");
    window.press(Key::Enter);
    assert!(!window.app.checking_password);
    window.app.wait_until = Some(Instant::now());
    window.frame(vec![]);
    assert_eq!(window.app.typed.message, Message::WaitIsOver);
    window.frame(vec![]);
    window.type_text("123456");
    window.press(Key::Enter);
    window.until(|app| app.access.is_some());
}

#[test]
fn no_page_opens_without_signing_in() {
    for start in [
        Start::More,
        Start::Confirm(Action::Thaw),
        Start::Confirm(Action::Setup),
        Start::Password(PasswordPage::Change),
        Start::Places,
        Start::ThawFirst,
        Start::Administrator,
        Start::Password(PasswordPage::Reset),
    ] {
        let (demo, _) = demo::scene("signin-frozen").unwrap();
        let access = demo.access();
        assert_eq!(Window::with(demo, start, access).app.page, Page::Home);
    }
}

#[test]
fn commands_do_not_run_without_signing_in() {
    let mut window = Window::open("signin-frozen");
    window.app.run(Action::Thaw);
    assert!(window.app.running.is_none());
}

#[test]
fn five_minutes_without_use_sign_out_and_cancel_the_question() {
    let mut window = Window::open("confirm-freeze");
    window.frame(vec![]);
    assert_eq!(window.app.page, Page::Confirm(Action::Freeze));
    window.app.last_use = long_ago() + Duration::from_secs(2);
    window.frame(vec![Input::PointerMoved(pos2(5.0, 5.0))]);
    assert!(
        window.app.last_use.elapsed() < Duration::from_secs(1),
        "moving the mouse is use"
    );
    assert!(window.app.access.is_some());
    window.app.last_use = long_ago();
    window.frame(vec![Input::PointerMoved(pos2(9.0, 5.0))]);
    assert!(window.app.access.is_none());
    assert_eq!(window.app.page, Page::Home);
    assert!(window.app.was_signed_out);
}

#[test]
fn nobody_is_signed_out_while_a_command_runs() {
    let mut window = Window::open("running-thaw");
    window.app.last_use = long_ago();
    window.frame(vec![]);
    assert!(window.app.access.is_some());
}

#[test]
fn a_forgotten_new_password_does_not_stay_in_memory() {
    let mut window = Window::open("setup-password");
    window.type_text("123456");
    assert_eq!(window.app.typed.new.as_str(), "123456");
    window.app.last_use = long_ago();
    window.frame(vec![]);
    assert!(window.app.typed.new.is_empty());
    assert!(!window.app.was_signed_out);
}

#[test]
fn setup_needs_the_same_new_password_twice() {
    let mut window = Window::open("setup-password");
    window.type_text("123456");
    window.press(Key::Enter);
    window.type_text("12345");
    window.press(Key::Enter);
    assert_eq!(window.app.page, Page::Password(PasswordPage::Create));
    window.type_text("123456");
    window.press(Key::Enter);
    assert_eq!(window.app.page, Page::Confirm(Action::Setup));
}

#[test]
fn a_question_starts_with_the_safe_answer() {
    let mut window = Window::open("confirm-discard");
    window.press(Key::Enter);
    assert_eq!(window.app.page, Page::Home);
    assert!(window.app.running.is_none());
}

#[test]
fn a_late_answer_does_not_hide_a_newer_state() {
    let mut window = Window::open("thawed");
    let number = window.app.check_number;
    window.app.checking_since = Some(Instant::now());
    window.app.check_anew();
    let failed = Err(Failure {
        message: "old".into(),
        detail: None,
        ..Default::default()
    });
    window
        .app
        .sender
        .send(Event::Status(number, failed))
        .unwrap();
    window.until(|app| app.status.is_some());
    assert_eq!(window.app.state(), State::Thawed);
}

#[test]
fn the_strip_shows_the_result_of_the_open_question() {
    assert_eq!(
        Window::open("confirm-thaw").app.next().unwrap().0,
        State::Thawed
    );
    assert_eq!(
        Window::open("confirm-freeze").app.next().unwrap().0,
        State::Frozen
    );
    assert_eq!(Window::open("thawed").app.next().unwrap().0, State::Thawed);
    assert_eq!(Window::open("getting-ready").app.next(), None);
    assert_eq!(Window::open("missing").app.next(), None);
}

#[test]
fn a_changed_password_is_used_from_then_on() {
    let mut window = Window::open("change-password");
    window.type_text("123456");
    window.press(Key::Enter);
    window.type_text("abcdef");
    window.press(Key::Enter);
    window.type_text("abcdef");
    window.press(Key::Enter);
    window.until(|app| app.page == Page::Home);
    assert_eq!(window.app.access.as_ref().unwrap().as_str(), "abcdef");
}

#[test]
fn the_cursor_is_in_the_field_when_the_window_comes_back() {
    let mut window = Window::open("signin-frozen");
    window.press(Key::Tab);
    window.type_text("123");
    assert!(
        window.app.typed.old.is_empty(),
        "the Show button has the focus"
    );
    window.frame(vec![Input::WindowFocused(true)]);
    window.type_text("123");
    assert_eq!(window.app.typed.old.as_str(), "123");
}

#[test]
fn an_untouched_window_does_not_redraw() {
    // "checking" never gets an answer, and counts the seconds.
    for name in demo::STATES.iter().filter(|name| **name != "checking") {
        let mut window = Window::open(name);
        window.until(|app| app.checking_since.is_none());
        window.until(|app| !app.checking_password);
        for _ in 0..5 {
            window.frame(vec![]);
        }
        let app = &window.app;
        // These show time going by, or look again soon because the state is about to change.
        let least = match app.state() {
            _ if app.running.is_some() => Duration::from_millis(200),
            _ if app.wait_until.is_some() => Duration::from_millis(1),
            State::GettingReady => Duration::from_secs(3),
            State::Saving | State::Problem => Duration::from_secs(7),
            _ => Duration::from_secs(25),
        };
        assert!(
            window.delay >= least,
            "{name} draws again after {:?}",
            window.delay
        );
    }
}

#[test]
fn a_forgotten_password_restarts_to_the_original_windows_after_a_question() {
    let mut window = Window::open("forgot");
    window.press(Key::Tab);
    window.press(Key::Enter);
    assert_eq!(window.app.page, Page::Confirm(Action::Rescue));
    assert_eq!(window.app.next().unwrap().0, State::Original);
    window.press(Key::Enter);
    assert_eq!(window.app.page, Page::Forgot, "Cancel comes first");

    window.app.open(Page::Confirm(Action::Rescue));
    window.frame(vec![]);
    window.press(Key::Tab);
    window.press(Key::Enter);
    window.until(|app| app.restarting.is_some());
    assert!(window.app.access.is_none());

    let mut window = Window::open("forgot-refused");
    window.until(|app| app.running.is_none());
    assert_eq!(window.app.page, Page::Forgot);
    assert!(window.app.notice.is_none() && window.app.restarting.is_none());

    let mut window = Window::open("forgot-error");
    window.until(|app| app.notice.is_some() && app.status.is_some());
    assert_eq!(window.app.page, Page::Forgot);
}

#[test]
fn with_a_start_menu_the_window_shows_it_without_the_password() {
    for (name, wipes) in [
        ("forgot-menu", true),
        ("forgot-menu-thawed", false),
        ("no-password-menu", true),
    ] {
        let mut window = Window::open(name);
        window.wait();
        assert_eq!(window.shows("since it started is lost"), wipes, "{name}");
        assert!(window.shows("“Original Windows (owner only)”"), "{name}");
        assert!(window.shows("Rewind has no way around it"), "{name}");
        for untested in ["Shift", "power button", Action::Rescue.label()] {
            assert!(!window.shows(untested), "{name}: {untested}");
        }
        window.click(window.find(Action::Menu.label()));
        assert_eq!(window.app.page, Page::Confirm(Action::Menu), "{name}");
        window.wait();
        assert!(window.shows("A menu comes first"), "{name}");
        window.click(window.find("Restart"));
        window.until(|app| app.restarting.is_some());
        window.frame(vec![]);
        assert!(window.shows("You have 10 seconds"), "{name}");
        assert!(window.app.access.is_none());
    }
}

#[test]
fn the_button_for_the_menu_is_visible_in_a_small_window() {
    for name in ["forgot-menu", "forgot-menu-open", "no-password-menu"] {
        let mut window = Window::open(name);
        window.size = vec2(771.0, 382.0);
        window.until(|app| app.running.is_none() && app.status.is_some());
        for _ in 0..3 {
            window.frame(vec![]);
        }
        assert!(window.shows(Action::Menu.label()), "{name}");
    }
}

#[test]
fn with_a_start_menu_the_old_way_is_never_used() {
    let mut window = Window::open("forgot-menu");
    assert!(!window.app.allowed(Page::Confirm(Action::Rescue)));
    // Not even if something still asks for it.
    window.app.run(Action::Rescue);
    assert!(window.app.running.is_none());
    let window = Window::open("forgot");
    assert!(!window.app.allowed(Page::Confirm(Action::Menu)));
}

#[test]
fn a_refused_menu_says_why_on_the_same_page() {
    for (name, words) in [
        ("forgot-menu-update", "Restart this PC from the Start menu"),
        ("forgot-menu-open", "no password: Shop."),
    ] {
        let mut window = Window::open(name);
        window.until(|app| app.running.is_none() && app.status.is_some());
        window.frame(vec![]);
        assert_eq!(window.app.page, Page::Forgot, "{name}");
        assert!(window.shows(words), "{name}");
        assert!(window.app.restarting.is_none(), "{name}");
    }
}

#[test]
fn a_drive_is_changed_after_a_question_and_the_page_stays() {
    let mut window = Window::open("places-thawed");
    window.app.open(Page::Confirm(Action::Place(PlaceJob::Set(
        PlaceId::Drive('D'),
        DriveMode::Frozen,
    ))));
    window.frame(vec![]);
    window.press(Key::Tab);
    window.press(Key::Enter);
    window.until(|app| app.running.is_none() && app.checking_since.is_none());
    assert_eq!(window.app.page, Page::Places);
    let drive = &window.app.known().unwrap().drives[0];
    assert_eq!(drive.next_mode, DriveMode::Frozen);
    assert!(drive.note.is_some());
    assert!(window.app.notice.is_none(), "the work is not done yet");
}

#[test]
fn a_refusal_is_shown_at_the_drive_or_folder_and_not_as_a_general_error() {
    for (name, about) in [
        ("places-drive-refused", About::Place(PlaceId::Drive('D'))),
        ("places-folder-refused", About::Path(r"C:\Windows".into())),
    ] {
        let mut window = Window::open(name);
        window.until(|app| app.running.is_none());
        assert_eq!(window.app.page, Page::Places);
        assert_eq!(window.app.refused.as_ref().unwrap().0, about);
        assert!(window.app.notice.is_none());
        window.until(|app| app.checking_since.is_none());
        for _ in 0..60 {
            window.frame(vec![]);
        }
        assert!(window.shows("Close this message"), "{name}: out of sight");
    }
}

#[test]
fn a_picked_folder_leads_to_a_question() {
    let mut window = Window::open("places-thawed");
    window.app.pick_folder();
    window.until(|app| !app.picking);
    let question = Page::Confirm(Action::Place(PlaceJob::Add(DriveMode::AlwaysThawed)));
    assert_eq!(window.app.page, question);
    window.app.close_page();
    window.app.picked(Some(r"D:\".into()));
    assert_eq!(window.app.page, Page::Places);
    assert!(window.app.refused.is_some());
}

#[test]
fn an_administrator_window_replaces_this_one_only_if_the_user_agrees() {
    let mut window = Window::open("administrator");
    window.app.open_as_administrator(None);
    window.until(|app| !app.opening);
    assert!(window.app.is_replaced);

    let mut window = Window::open("administrator-refused");
    window.app.open_as_administrator(None);
    window.until(|app| !app.opening);
    assert!(!window.app.is_replaced);
    assert!(window.app.refused.is_none() && window.app.notice.is_none());
}

#[test]
fn a_folder_is_chosen_before_windows_asks_for_an_administrator() {
    let mut window = Window::open("administrator");
    window.app.open(Page::Places);
    window.app.picked(Some(r"D:\".into()));
    assert_eq!(
        window.app.page,
        Page::Places,
        "refused without the question"
    );
    window.app.picked(Some(r"D:\School".into()));
    assert_eq!(window.app.page, Page::Administrator);

    // The new window asks for the password, and then about the folder.
    let mut window = Window::open("signin-thawed");
    window.app.folder_to_add = Some(r"D:\School".into());
    window.frame(vec![]);
    assert_eq!(window.app.page, Page::Home);
    window.type_text("123456");
    window.press(Key::Enter);
    window.until(|app| app.access.is_some());
    let question = Page::Confirm(Action::Place(PlaceJob::Add(DriveMode::Frozen)));
    assert_eq!(window.app.page, question);
    assert_eq!(window.app.setup.added, r"D:\School");
}

#[test]
fn a_frozen_pc_must_be_thawed_before_a_folder_is_chosen() {
    let mut window = Window::open("places");
    window.app.picked(Some(r"D:\School".into()));
    assert_eq!(window.app.page, Page::ThawFirst);
}

#[test]
fn a_new_drive_setting_is_sent_with_setup_and_folders_follow_it() {
    let (demo, _) = demo::scene("setup-folders").unwrap();
    let drives = demo.status().unwrap().drives;
    let mut setup = SetupForm::demo();
    assert_eq!(setup.choices().freeze_folders, [r"D:\School computers"]);
    setup.set_drive('D', DriveMode::Frozen, &drives);
    let choices = setup.choices();
    assert_eq!(choices.freeze_drives, ['D']);
    assert!(choices.freeze_folders.is_empty());
    assert_eq!(choices.keep_outside.len(), 1);
    setup.set_drive('D', DriveMode::AlwaysThawed, &drives);
    assert_eq!(setup.choices().freeze_folders, [r"D:\School computers"]);
}

#[test]
fn an_old_copy_can_be_deleted_only_when_nothing_needs_it() {
    let mut window = Window::open("confirm-old-copy");
    window.press(Key::Tab);
    window.press(Key::Enter);
    window.until(|app| app.running.is_none() && app.checking_since.is_none());
    assert_eq!(window.app.page, Page::Places);
    let left = &window.app.known().unwrap().old_copies;
    assert!(left.len() == 1 && left[0].needed);

    // Back, Change, Add a folder, and nothing for the copy that is still needed.
    let focus = |window: &Window| window.context.memory(|memory| memory.focused());
    let mut places = std::collections::HashSet::new();
    for _ in 0..12 {
        window.press(Key::Tab);
        places.extend(focus(&window));
    }
    assert_eq!(places.len(), 4, "with Sign out of Rewind");
}

#[test]
fn a_forgotten_password_can_be_replaced_in_every_original_windows() {
    for name in ["signin-original", "unprotected-signin"] {
        let mut window = Window::open(name);
        assert!(window.shows("Set a new password"), "{name}");
        window.app.open(Page::Password(PasswordPage::Reset));
        window.app.check();
        window.until(|app| app.checking_since.is_none());
        assert_eq!(window.app.page, Page::Password(PasswordPage::Reset));
    }
}

#[test]
fn everybody_sees_that_the_pc_is_not_protected_and_can_restart_it() {
    let mut window = Window::open("unprotected");
    assert!(window.app.access.is_none());
    assert!(window.shows("Rewind did not start") && window.shows("Restart PC"));
    let page_after_check = |window: &mut Window, action| {
        window.app.open(Page::Confirm(action));
        window.app.check();
        window.until(|app| app.checking_since.is_none());
        window.app.page
    };
    let restart = page_after_check(&mut window, Action::Restart);
    assert_eq!(restart, Page::Confirm(Action::Restart));
    // Everything else still needs the owner password.
    for action in [Action::Repair, Action::RollBack, Action::Remove] {
        assert_eq!(page_after_check(&mut window, action), Page::Home);
        window.app.run(action);
        assert!(window.app.running.is_none(), "{action:?}");
    }

    let mut window = Window::open("signin-original");
    let restart = page_after_check(&mut window, Action::Restart);
    assert_eq!(restart, Page::Home);
}

#[test]
fn a_warning_is_shown_beside_the_state_and_beside_a_problem() {
    for (name, state) in [
        ("frozen-warning", State::Frozen),
        ("problem-warning", State::Problem),
    ] {
        let window = Window::open(name);
        assert_eq!(window.app.state(), state);
        assert!(
            window.shows("Do this soon") && window.shows("getting full"),
            "{name}"
        );
        assert!(!window.shows("You do not need to do anything"));
    }
    assert!(!Window::open("frozen").shows("Do this soon"));
}

#[test]
fn a_size_that_fits_is_filled_in_after_a_refused_setup() {
    let mut window = Window::open("setup-too-big");
    window.until(|app| app.running.is_none() && app.checking_since.is_none());
    window.frame(vec![]);
    assert!(window.shows("A size of 57 GB fits."));
    assert_eq!(window.app.setup.choices().size_gb, Some(57));
}

#[test]
fn a_double_click_on_next_does_not_start_setup() {
    let mut window = Window::open("not-installed");
    window.wait();
    let next = window.find("Next");
    window.click(next);
    let create = Page::Password(PasswordPage::Create);
    assert_eq!(window.app.page, create);

    window.app.typed.new = "123456".into();
    window.app.typed.again = "123456".into();
    window.wait();
    let next = window.find("Next");
    window.click(next);
    assert_eq!(window.app.page, Page::Confirm(Action::Setup));
    let start = window.find("Start setup");
    assert!((start - next).length() < 60.0, "the same place");
    // The second click, on both places.
    for at in [next, start] {
        window.click(at);
        assert!(window.app.running.is_none());
        assert_eq!(window.app.page, Page::Confirm(Action::Setup));
    }
    window.wait();
    window.click(start);
    assert!(window.app.running.is_some());
}

#[test]
fn every_button_that_changes_the_pc_ignores_an_early_click() {
    let confirmations = demo::STATES.iter().filter(|name| name.contains("confirm"));
    let mut count = 0;
    for name in confirmations {
        let mut window = Window::open(name);
        let Page::Confirm(action) = window.app.page else {
            panic!("{name}");
        };
        let status = window.app.known().unwrap().clone();
        let ask = action.confirmation(&status, &window.app.setup.added);
        let confirm = window.find(ask.unwrap().confirm);
        window.wait();
        // The page has just opened.
        window.app.seen.0 = None;
        window.click(confirm);
        let has_run = |app: &App| app.running.is_some() || app.restarting.is_some();
        assert!(!has_run(&window.app), "{name} ran too early");
        window.wait();
        window.click(confirm);
        assert!(has_run(&window.app), "{name} never runs");
        count += 1;
    }
    assert!(count >= 15, "only {count}");
}

#[test]
fn after_a_wrong_password_the_owner_can_type_again_at_once() {
    let mut window = Window::open("signin-frozen");
    window.wait();
    window.app.typed.old = "654321".into();
    let button = window.find("Sign in");
    window.click(button);
    window.until(|app| app.typed.message == Message::Wrong);
    window.frame(vec![]);
    window.frame(vec![Input::Text("123456".into())]);
    assert_eq!(window.app.typed.old.as_str(), "123456");
}

#[test]
fn a_wrong_password_with_enter_keeps_the_cursor_in_the_field() {
    let mut window = Window::open("frozen");
    window.wait();
    let link = window.find("Sign out of Rewind");
    window.click(link);
    assert!(window.app.access.is_none());
    for wrong in ["wrong1", "wrong2"] {
        window.frame(vec![Input::Text(wrong.into())]);
        assert_eq!(
            window.app.typed.old.as_str(),
            wrong,
            "replaces the old text"
        );
        window.press(Key::Enter);
        window.until(|app| app.typed.message == Message::Wrong);
        let focus = window.context.memory(|memory| memory.focused());
        assert!(focus.is_some(), "no cursor after {wrong}");
        assert!(window.is_up_to_date(), "the cursor is not shown");
    }
}

#[test]
fn the_last_picture_is_the_right_one_on_every_page() {
    let mut old = vec![];
    for name in demo::STATES.iter().filter(|name| **name != "checking") {
        let (demo, start) = demo::scene(name).unwrap();
        let access = demo.access();
        let mut window = Window::with(demo, start, access);
        window.until(|app| app.checking_since.is_none() && !app.checking_password);
        // These show how time goes by.
        if window.app.running.is_some() || window.app.wait_until.is_some() {
            continue;
        }
        if !window.is_up_to_date() {
            old.push(*name);
        }
    }
    assert!(old.is_empty(), "old pictures: {old:?}");
}

fn password_field_is_shown(window: &Window) -> bool {
    window.shows("Owner password that you chose for setup")
}

/// Nothing on the page may lead anywhere but to removing what setup left behind.
fn offers_only_to_remove(window: &Window) {
    assert_eq!(window.app.state(), State::Unfinished);
    assert!(window.shows("Setup did not finish. This PC still runs the original Windows."));
    window.find(password::REMOVE_UNFINISHED);
    for wrong in [
        "Set a new password",
        "No owner password on this PC",
        "ORIGINAL",
        "UNKNOWN",
        "Restart PC",
        "Repair Rewind",
        "More options",
        "uninstall",
    ] {
        assert!(!window.shows(wrong), "{wrong}");
    }
}

#[test]
fn after_a_crash_of_setup_the_window_removes_the_rest_and_starts_again() {
    for name in ["setup-stopped", "setup-stopped-late"] {
        let mut window = Window::open(name);
        window.until(|app| app.running.is_none() && app.status.is_some());
        window.wait();
        offers_only_to_remove(&window);
        assert!(!password_field_is_shown(&window), "it was typed just now");
        window.click(window.find("Show details for support"));
        assert!(window.shows("exit code: 0xc0000005"));

        window.click(window.find(password::REMOVE_UNFINISHED));
        window.until(|app| app.running.is_none() && app.status.is_some());
        assert_eq!(window.app.state(), State::NotSetUp, "{name}");
        assert!(window.app.access.is_none());
        assert!(window.shows("You can start setup again."));
        window.find("Next");
    }
}

#[test]
fn a_setup_that_stopped_before_it_changed_anything_can_start_again() {
    let mut window = Window::open("setup-stopped-early");
    window.until(|app| app.running.is_none() && app.status.is_some());
    assert_eq!(window.app.state(), State::NotSetUp);
    assert!(window.shows("Rewind stopped unexpectedly."));
    window.find("Next");
}

#[test]
fn an_unfinished_setup_found_later_is_removed_without_the_password() {
    let mut window = Window::open("unfinished");
    offers_only_to_remove(&window);
    assert!(!password_field_is_shown(&window));
    window.wait();
    window.click(window.find(password::REMOVE_UNFINISHED));
    window.until(|app| app.running.is_none() && app.status.is_some());
    assert_eq!(window.app.state(), State::NotSetUp);
}

#[test]
fn the_password_of_an_unfinished_setup_is_asked_only_after_a_refusal() {
    let (demo, _) = demo::scene("unfinished-password").unwrap();
    let mut window = Window::with(demo, Start::Home, None);
    offers_only_to_remove(&window);
    assert!(!password_field_is_shown(&window));
    let remove = |window: &mut Window| {
        window.wait();
        window.click(window.find(password::REMOVE_UNFINISHED));
        window.until(|app| app.running.is_none() && app.status.is_some());
        window.frame(vec![]);
    };
    remove(&mut window);
    assert_eq!(window.app.typed.message, Message::Empty);
    assert!(password_field_is_shown(&window));
    window.frame(vec![Input::Text("654321".into())]);
    remove(&mut window);
    assert_eq!(window.app.typed.message, Message::Wrong);
    offers_only_to_remove(&window);
    // The wrong password is selected, so typing replaces it.
    window.frame(vec![Input::Text("123456".into())]);
    window.press(Key::Enter);
    window.until(|app| app.running.is_none() && app.status.is_some());
    assert_eq!(window.app.state(), State::NotSetUp);
    assert!(window.app.typed.is_empty());
}

#[test]
fn the_password_field_of_an_unfinished_setup_is_visible_in_the_smallest_window() {
    let mut window = Window::open("unfinished-password");
    window.size = vec2(771.0, 382.0);
    window.frame(vec![]);
    window.frame(vec![]);
    offers_only_to_remove(&window);
    assert!(password_field_is_shown(&window));
    let (field, button) = (
        window.find("Show").y,
        window.find(password::REMOVE_UNFINISHED).y,
    );
    assert!(field + 46.0 <= button, "{field} {button}");
}

#[test]
fn no_other_page_opens_while_a_setup_is_unfinished() {
    let window = Window::open("unfinished");
    for page in [
        Page::More,
        Page::Forgot,
        Page::Places,
        Page::Password(PasswordPage::Reset),
        Page::Password(PasswordPage::Create),
        Page::Confirm(Action::Setup),
        Page::Confirm(Action::Repair),
        Page::Confirm(Action::Rescue),
    ] {
        assert!(!window.app.allowed(page), "{page:?}");
    }
}

#[test]
fn the_details_of_a_crash_stay_when_the_owner_comes_back_late() {
    let mut window = Window::open("setup-stopped");
    window.until(|app| app.running.is_none() && app.status.is_some());
    window.app.last_use = Instant::now() - SIGN_OUT_AFTER;
    window.frame(vec![]);
    window.frame(vec![]);
    assert!(window.app.access.is_none());
    offers_only_to_remove(&window);
    window.wait();
    window.click(window.find("Show details for support"));
    assert!(window.shows("exit code: 0xc0000005"), "still there");
}

#[test]
fn a_command_that_dies_says_so_and_what_the_state_is() {
    let mut window = Window::open("error-stopped");
    window.until(|app| app.notice.is_some() && app.status.is_some());
    assert!(window.shows("Rewind stopped unexpectedly"));
    assert!(window.shows("This PC is still THAWED."));
}

/// The real way to run `rewind.exe`, with a program that dies in the middle of setup.
#[cfg(unix)]
#[test]
fn a_real_program_that_dies_in_the_middle_of_setup() {
    let folder = std::env::temp_dir().join(format!("rewind-ui-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let program = folder.join("rewind");
    let status = |status: Status| serde_json::to_string(&status).unwrap();
    let before = demo::scene("not-installed").unwrap().0.status().unwrap();
    let after = demo::scene("unfinished").unwrap().0.status().unwrap();
    let script = format!(
        "cd '{}'\ncase $1 in\n\
         status) if [ -e copy ]; then echo '{}'; else echo '{}'; fi;;\n\
         setup) touch copy; echo 'Creating the sessions...'; sleep 20 & kill -9 $$;;\n\
         uninstall) read -r word; [ \"$word\" = 123456 ] && rm copy && \
         echo '{{\"ok\":true,\"message\":\"Removed.\",\"will_restart\":false}}';;\n\
         esac\n",
        folder.display(),
        status(after),
        status(before),
    );
    let backend = crate::runner::Rewind::script(program, &script);
    let mut window = Window::with(backend, Start::Home, None);
    assert_eq!(window.app.state(), State::NotSetUp);
    window.app.typed.new = "123456".into();
    window.app.run(Action::Setup);
    window.until(|app| app.running.is_none() && app.status.is_some());
    window.wait();
    offers_only_to_remove(&window);
    window.click(window.find(password::REMOVE_UNFINISHED));
    window.until(|app| app.running.is_none() && app.status.is_some());
    assert_eq!(window.app.state(), State::NotSetUp);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn unknown_free_space_is_not_shown_as_zero() {
    let mut window = Window::open("more");
    if let Some(Ok(status)) = &mut window.app.status {
        status.free_gb = 0;
    }
    window.frame(vec![]);
    assert!(window.shows("free space unknown"));
    assert!(!window.shows("0 GB free"));
}

/// No red text or button may lead to a restart that fails.
fn does_not_lead_to_a_restart(window: &Window) {
    for wrong in [
        "Restart PC",
        "Restart the PC",
        "Try this first",
        "Changes are kept",
    ] {
        assert!(!window.shows(wrong), "{wrong}");
    }
    assert!(window.shows("Windows may not start."));
}

#[test]
fn a_full_disk_in_the_original_windows_leads_with_making_room() {
    for name in ["unprotected-full", "unprotected-full-home", "original-full"] {
        let mut window = Window::open(name);
        does_not_lead_to_a_restart(&window);
        assert!(window.shows("Delete or move at least 24 GB"), "{name}");
        assert!(window.shows("everything since the last thaw is lost"));
        window.find("Delete changes");
        // The main button checks. When there is room, the restart is back.
        window.wait();
        let room = if window.app.access.is_some() {
            "unprotected-home"
        } else {
            "unprotected"
        };
        window.app.backend = Arc::new(demo::scene(room).unwrap().0);
        let main = window.find_first("Check again");
        window.click(main);
        window.until(|app| app.checking_since.is_none());
        window.frame(vec![]);
        window.find("Restart PC");
        assert!(!window.shows("Delete or move"), "{name}");
    }
}

#[test]
fn damaged_changes_are_deleted_first() {
    let window = Window::open("unprotected-damaged");
    does_not_lead_to_a_restart(&window);
    assert!(window.shows("The changes since the last thaw are damaged."));
    window.find("Delete changes");

    let mut window = Window::open("unprotected-damaged-home");
    does_not_lead_to_a_restart(&window);
    window.wait();
    window.click(window.find("Delete changes"));
    assert_eq!(window.app.page, Page::Confirm(Action::Discard));
    assert!(window.shows("Everything you installed or changed since you thawed this PC."));
    assert!(window.shows("This makes room on the disk."));
}

#[test]
fn a_freeze_that_finds_damaged_changes_says_it_once_and_offers_to_delete_them() {
    let mut window = Window::open("freeze-damaged");
    window.until(|app| app.running.is_none() && app.status.is_some());
    assert_eq!(window.app.state(), State::Problem);
    assert!(window.app.notice.is_none(), "the page says it already");
    assert!(window.shows("The changes since the last thaw are damaged."));
    for wrong in [
        "Try this first",
        "Restart PC",
        "Still a problem after a restart?",
    ] {
        assert!(!window.shows(wrong), "{wrong}");
    }
    window.find("Freeze PC");
    window.wait();
    window.click(window.find("Delete changes"));
    assert_eq!(window.app.page, Page::Confirm(Action::Discard));
    assert!(window.shows("The PC restarts now and is FROZEN."));
}

fn lines(passwords: &[Secret]) -> Vec<&str> {
    passwords.iter().map(Secret::as_str).collect()
}

impl Window {
    /// Opens the first page of setup and goes to the last one before the question.
    fn next(&mut self) {
        self.wait();
        self.click(self.find("Next"));
    }
}

/// From the first page to the question, as the owner does it.
#[test]
fn setup_asks_for_the_password_of_the_original_windows() {
    let (demo, _) = demo::scene("setup-signin").unwrap();
    let mut window = Window::with(demo, Start::Home, None);
    window.until(|app| app.accounts.is_some());
    window.frame(vec![]);
    assert!(window.shows("Step 1 of 4: What to keep"));
    window.next();
    assert!(window.shows("Step 2 of 4: Owner password"));
    window.type_text("rewind1");
    window.press(Key::Enter);
    window.type_text("rewind1");
    window.next();
    assert!(window.shows("Step 3 of 4: Password for the original Windows"));
    assert!(window.shows("It becomes the Windows password of Shop there."));

    // Not the same as for Rewind, and it says why.
    window.type_text("rewind1");
    window.press(Key::Enter);
    window.type_text("rewind1");
    window.next();
    assert!(window.shows("Not the Rewind password: if you forget it, you need this one."));
    // The cursor is in the first field, with its text selected.
    window.type_text("windows1");
    window.press(Key::Enter);
    window.type_text("windows1");
    assert_eq!(window.app.typed.original_again.as_str(), "rewind1windows1");
    window.next();
    assert!(window.shows("The two passwords are not the same."));
    window.type_text("windows1");
    window.next();
    assert!(window.shows("Step 4 of 4: Check that you can sign in"));
    window.next();
    assert!(window.shows("Type the Windows password."));

    // The help and the way back keep everything that was typed.
    window.wait();
    window.click(window.find("I only know my PIN"));
    assert!(window.shows("net user \"Owner\" *"));
    assert!(window.shows("First know what can be lost"));
    window.wait();
    window.click(window.find("Back"));
    window.type_text("mine");
    window.next();
    assert_eq!(window.app.page, Page::Confirm(Action::Setup));
    assert_eq!(
        lines(&window.app.setup_passwords()),
        ["rewind1", "windows1", "mine"]
    );
    window.wait();
    window.press(Key::Escape);
    assert_eq!(window.app.page, Page::Password(PasswordPage::SignIn));
    window.press(Key::Escape);
    window.press(Key::Escape);
    assert_eq!(window.app.page, Page::Password(PasswordPage::Create));
    window.press(Key::Escape);
    assert!(window.app.typed.is_empty(), "nothing stays in memory");
}

#[test]
fn an_older_rewind_gets_one_password_as_before() {
    let mut window = Window::open("setup-password");
    window.until(|app| app.accounts.is_some());
    window.frame(vec![]);
    assert!(window.shows("Step 2 of 2: Owner password"));
    window.app.typed.new = "rewind1".into();
    assert_eq!(lines(&window.app.setup_passwords()), ["rewind1"]);
    assert_eq!(
        window.app.setup_page_after(PasswordPage::Create),
        Page::Confirm(Action::Setup)
    );
}

#[test]
fn setup_waits_for_the_check_of_the_accounts() {
    let mut window = Window::open("setup-password");
    window.until(|app| app.accounts.is_some());
    window.app.accounts = None;
    window.app.typed.new = "rewind1".into();
    window.app.typed.again = "rewind1".into();
    window.frame(vec![]);
    window.wait();
    window.click(window.find("Checking…"));
    assert_eq!(window.app.page, Page::Password(PasswordPage::Create));
}

#[test]
fn setup_does_not_start_without_a_way_to_sign_in() {
    let mut window = Window::open("setup-no-administrator");
    window.until(|app| app.accounts.is_some());
    window.frame(vec![]);
    assert!(window.shows("Setup cannot start yet"));
    assert!(!window.shows("Next"));
    window.wait();
    window.click(window.find("Check again"));
    window.until(|app| !app.checking_accounts);
    assert!(window.app.setup_problem().is_some());
}

#[test]
fn a_password_that_setup_refuses_is_asked_for_again() {
    for (name, page, words) in [
        (
            "setup-signin-wrong",
            PasswordPage::SignIn,
            "The Windows password of \"Owner\" is wrong.",
        ),
        (
            "setup-signin-locked",
            PasswordPage::SignIn,
            "The account is locked.",
        ),
        (
            "setup-original-refused",
            PasswordPage::Original,
            "at least 8 characters",
        ),
    ] {
        let mut window = Window::open(name);
        window.until(|app| app.running.is_none() && app.accounts.is_some());
        window.frame(vec![]);
        assert_eq!(window.app.page, Page::Password(page), "{name}");
        assert!(window.shows(words), "{name}");
        assert_eq!(window.app.typed.new.as_str(), "123456", "still there");
    }
}

#[test]
fn removing_rewind_asks_for_the_password_and_warns_without_it() {
    let mut window = Window::open("remove-password");
    window.next();
    assert!(window.shows("Type the password, or choose “I do not know it”."));
    window.type_text("windows1");
    window.next();
    assert_eq!(window.app.page, Page::Confirm(Action::Remove));
    assert!(!window.shows("You did not type the password"));
    let sent = window.app.uninstall_passwords("123456".into());
    assert_eq!(lines(&sent), ["123456", "windows1"]);
    window.press(Key::Escape);
    assert_eq!(
        window.app.page,
        Page::Password(PasswordPage::Remove),
        "back to the password"
    );
    window.wait();
    window.click(window.find("I do not know it"));
    assert!(window.shows("You did not type the password for the original Windows"));
    let sent = window.app.uninstall_passwords("123456".into());
    assert_eq!(lines(&sent), ["123456", ""]);
    // Without such a password, everything is as before.
    let window = Window::open("confirm-remove");
    let sent = window.app.uninstall_passwords("123456".into());
    assert_eq!(lines(&sent), ["123456"]);

    let mut window = Window::open("remove-password-wrong");
    window.until(|app| app.running.is_none());
    window.frame(vec![]);
    assert_eq!(window.app.page, Page::Password(PasswordPage::Remove));
    assert!(window.shows("The password for the original Windows is wrong."));
}

#[test]
fn a_setup_that_stopped_gives_the_accounts_back() {
    let (demo, _) = demo::scene("setup-stopped").unwrap();
    let mut window = Window::with(demo, Start::Home, None);
    window.until(|app| app.accounts.is_some());
    window.app.typed.new = "123456".into();
    window.app.typed.original = "windows1".into();
    window.app.run(Action::Setup);
    window.until(|app| app.running.is_none() && app.is_unfinished());
    let sent = window.app.uninstall_passwords("123456".into());
    assert_eq!(lines(&sent), ["123456", "windows1"], "this window knows it");
    window
        .app
        .unfinished_is_removed("Done. These accounts of Windows keep the password: Shop.");
    let Some(Notice::Done(text)) = &window.app.notice else {
        panic!("nothing is said");
    };
    assert!(text.ends_with("keep the password: Shop."));

    let window = Window::open("unfinished");
    let sent = window.app.uninstall_passwords(Secret::default());
    assert_eq!(lines(&sent), [""], "works without it");
}

#[test]
fn the_field_with_the_cursor_is_visible_in_a_small_window() {
    for (name, label) in [
        ("setup-original", "New password"),
        ("setup-signin-two", "Windows password"),
        ("setup-signin-wrong", "Windows password"),
        ("remove-password", "Password"),
    ] {
        let (demo, start) = demo::scene(name).unwrap();
        let access = demo.access();
        let mut window = Window::with(demo, start, access);
        window.size = vec2(771.0, 382.0);
        window.until(|app| app.running.is_none() && app.status.is_some());
        window.app.focus_first = true;
        for _ in 0..3 {
            window.frame(vec![]);
        }
        window.is_up_to_date();
        assert!(window.shows(label), "{name}");
    }
}

#[test]
fn the_longest_problem_still_leaves_room_for_its_main_button() {
    let mut window = Window::open("frozen-not-clean");
    assert!(window.shows("Why the freeze failed"));
    assert!(window.shows("After you have made room."));
    assert!(window.shows("Only after you have made room."));
    window.wait();
    window.click(window.find_first("Check again"));
    assert_eq!(window.app.page, Page::Home);
}
