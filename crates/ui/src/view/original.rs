//! The password for the original Windows: chosen and checked before setup, and asked for again when
//! Rewind is removed.

use super::{
    App, Event, Notice, Page, PasswordPage,
    password::{Field, Message},
};
use crate::{
    accounts::{Accounts, Administrator},
    look::{
        Button, Look, RED, banner, heading, link, regular, ring, scrolling, strong, text_block,
        with_footer_buttons,
    },
    model::{self, Action, Failure, NewPasswordProblem},
    secret::Secret,
};
use egui::{Rect, Ui, vec2};

impl App {
    /// Asks once, because `rewind.exe` tries an empty password for each account, and Windows counts
    /// wrong ones.
    pub(super) fn check_accounts(&mut self) {
        if !self.checking_accounts {
            self.checking_accounts = true;
            self.work(|backend, send| send(Event::Accounts(backend.accounts())));
        }
    }

    pub(super) fn accounts_answer(&mut self, answer: Result<Option<Accounts>, Failure>) {
        self.checking_accounts = false;
        let is_new = self.accounts.replace(answer).is_some();
        self.administrator = 0;
        let Page::Password(page) = self.page else {
            return;
        };
        if self.setup_problem().is_some() {
            self.open(Page::Home);
        } else if is_new && page == PasswordPage::Pin {
            self.open(self.last_setup_page());
        }
    }

    fn known_accounts(&self) -> Option<&Accounts> {
        self.accounts.as_ref()?.as_ref().ok()?.as_ref()
    }

    /// Why setup cannot start on this PC.
    pub(super) fn setup_problem(&self) -> Option<Failure> {
        match self.accounts.as_ref()? {
            Err(failure) => Some(failure.clone()),
            Ok(accounts) => {
                let problem = accounts.as_ref()?.problem.clone()?;
                Some(Failure {
                    message: problem,
                    ..Default::default()
                })
            }
        }
    }

    /// The pages with passwords before setup, in their order.
    fn setup_pages(&self) -> Vec<PasswordPage> {
        let accounts = self.known_accounts();
        let original = accounts.is_some_and(|accounts| accounts.ask_new);
        let sign_in = accounts.is_some_and(|accounts| !accounts.ask_current.is_empty());
        [
            Some(PasswordPage::Create),
            original.then_some(PasswordPage::Original),
            sign_in.then_some(PasswordPage::SignIn),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub(super) fn last_setup_page(&self) -> Page {
        let last = self.setup_pages().pop();
        Page::Password(last.unwrap_or(PasswordPage::Create))
    }

    pub(super) fn setup_page_before(&self, page: PasswordPage) -> Page {
        let pages = self.setup_pages();
        let at = pages.iter().position(|p| *p == page).unwrap_or(0);
        at.checked_sub(1)
            .map_or(Page::Home, |before| Page::Password(pages[before]))
    }

    pub(super) fn setup_page_after(&self, page: PasswordPage) -> Page {
        let pages = self.setup_pages();
        let mut rest = pages.iter().skip_while(|p| **p != page).skip(1);
        rest.next()
            .map_or(Page::Confirm(Action::Setup), |next| Page::Password(*next))
    }

    /// "Step 2 of 3: Owner password". `None` is the first step. How many there are is only known
    /// after the check of the accounts.
    pub(super) fn step(&self, page: Option<PasswordPage>, name: &str) -> String {
        let pages = self.setup_pages();
        let at = pages.iter().position(|p| Some(*p) == page);
        let number = at.map_or(1, |at| at + 2);
        match self.accounts {
            Some(_) => format!("Step {number} of {}: {name}", pages.len() + 1),
            None => format!("Step {number}: {name}"),
        }
    }

    pub(super) fn chosen_administrator(&self) -> Option<&Administrator> {
        self.known_accounts()?.ask_current.get(self.administrator)
    }

    /// One per line, in the order that `rewind.exe setup` reads them. An older one knows only the
    /// first.
    pub(super) fn setup_passwords(&self) -> Vec<Secret> {
        let mut lines = vec![self.typed.new.copy()];
        if let Some(accounts) = self.known_accounts() {
            lines.push(if accounts.ask_new {
                self.typed.original.copy()
            } else {
                Secret::default()
            });
            if self.chosen_administrator().is_some() {
                lines.push(self.typed.windows.copy());
            }
        }
        lines
    }

    /// The accounts keep the password without this, so it is sent whenever it is known.
    pub(super) fn uninstall_passwords(&self, owner: Secret) -> Vec<Secret> {
        let original = if self.is_unfinished() {
            // Only this window knows it, if it ran the setup. Otherwise nothing more is asked.
            self.original_password.as_ref()
        } else {
            let was_set = self.known().is_some_and(|s| s.original_password_set);
            was_set.then_some(&self.typed.original)
        };
        [owner]
            .into_iter()
            .chain(original.map(Secret::copy))
            .collect()
    }

    /// Back to the page with the password that was refused. Nothing was changed yet.
    pub(super) fn ask_again(&mut self, page: PasswordPage, is_wrong: bool, why: String) {
        self.open(Page::Password(page));
        let field = match page {
            PasswordPage::SignIn => Field::Windows,
            _ => Field::Original,
        };
        self.typed.focus = Some((field, is_wrong));
        self.refused_password = Some(why);
    }

    pub(super) fn setup_problem_screen(&mut self, ui: &mut Ui, area: Rect, problem: &Failure) {
        scrolling(ui, area, |ui| {
            self.notice(ui);
            heading(ui, "Setup cannot start yet");
            banner(ui, RED, |ui| {
                text_block(ui, strong(&problem.message, 17.0));
            });
            ui.add_space(8.0);
            let text = if self.checking_accounts {
                "Checking…"
            } else {
                "Check again"
            };
            let again = Button::new(text, Look::Main)
                .id("check accounts")
                .size(280.0, 54.0)
                .font(20.0)
                .show(ui);
            if self.take_focus() {
                again.request_focus();
            }
            if again.clicked() {
                self.check_accounts();
            }
            ui.add_space(8.0);
            self.links_and_detail(ui, problem.detail.as_deref(), |_| {});
        });
    }

    fn refused_password(&self, ui: &mut Ui) {
        if let Some(why) = &self.refused_password {
            banner(ui, RED, |ui| text_block(ui, strong(why, 16.0)));
            ui.add_space(4.0);
        }
    }

    pub(super) fn original_password_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect) {
        const PAGE: PasswordPage = PasswordPage::Original;
        if self.take_focus() && self.typed.focus.is_none() {
            self.typed.focus = Some((Field::Original, false));
        }
        let title = self.step(Some(PAGE), "Password for the original Windows");
        let changes = self.known_accounts().map(Accounts::changes);
        let mut enter = false;
        let content = |ui: &mut Ui| {
            heading(ui, &title);
            self.refused_password(ui);
            let text = "The original Windows stays on this PC for repairs. This password keeps \
                        customers out of it. The Windows for customers does not change.";
            text_block(ui, regular(text, 16.0));
            text_block(ui, regular(&changes.unwrap_or_default(), 16.0));
            let text = "Write this password and the Rewind password on paper. Keep them away from \
                        the PCs.";
            text_block(ui, strong(text, 16.0));
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            if self.password_field(ui, Field::Original, "New password", true) {
                self.typed.focus = Some((Field::OriginalAgain, false));
            }
            enter = self.password_field(ui, Field::OriginalAgain, "Same password again", true);
            ui.add_space(-6.0);
            self.message_line(ui, None);
        };
        let (back, next) = back_and_next(ui, area, footer, content);
        if back {
            self.close_page();
        } else if next || enter {
            let typed = &mut self.typed;
            let (new, again) = (typed.original.as_str(), typed.original_again.as_str());
            let problem = if new == typed.new.as_str() {
                Err(NewPasswordProblem::SameAsRewind)
            } else {
                model::check_new_password(new, again)
            };
            match problem {
                Ok(()) => self.open(self.setup_page_after(PAGE)),
                Err(problem) => {
                    let field = if problem == NewPasswordProblem::NotTheSame {
                        Field::OriginalAgain
                    } else {
                        Field::Original
                    };
                    typed.message = Message::New(problem);
                    typed.focus = Some((field, true));
                }
            }
        }
    }

    pub(super) fn windows_password_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect) {
        const PAGE: PasswordPage = PasswordPage::SignIn;
        let Some(chosen) = self.chosen_administrator().cloned() else {
            if self.accounts.is_some() {
                self.close_page();
            }
            return;
        };
        if self.take_focus() && self.typed.focus.is_none() {
            self.typed.focus = Some((Field::Windows, false));
        }
        let title = self.step(Some(PAGE), "Check that you can sign in");
        let names: Vec<String> = self.known_accounts().map_or_else(Vec::new, |accounts| {
            let names = accounts.ask_current.iter();
            names.map(|account| account.name.clone()).collect()
        });
        let (mut enter, mut help) = (false, false);
        let content = |ui: &mut Ui| {
            heading(ui, &title);
            self.refused_password(ui);
            let text = "After setup, nobody gets into the original Windows without a password. \
                        So Rewind checks first that yours works.";
            text_block(ui, regular(text, 16.0));
            ui.add_space(6.0);
            if names.len() > 1 {
                text_block(
                    ui,
                    strong("Choose an account whose password you know:", 17.0),
                );
                ui.horizontal_wrapped(|ui| {
                    for (index, name) in names.iter().enumerate() {
                        let radio =
                            ui.radio_value(&mut self.administrator, index, regular(name, 16.0));
                        ring(ui, &radio, radio.rect);
                        if radio.clicked() {
                            self.typed.windows.wipe();
                            self.refused_password = None;
                            self.typed.focus = Some((Field::Windows, false));
                        }
                        ui.add_space(12.0);
                    }
                });
            }
            let kind = if chosen.microsoft {
                "Microsoft account, the password and not the PIN"
            } else {
                "the password and not the PIN"
            };
            text_block(ui, strong(&format!("{} ({kind})", chosen.name), 17.0));
            enter = self.password_field(ui, Field::Windows, "Windows password", true);
            self.message_line(ui, None);
            help = link(ui, "I only know my PIN");
        };
        let (back, next) = back_and_next(ui, area, footer, content);
        if back {
            self.close_page();
        } else if help {
            self.open(Page::Password(PasswordPage::Pin));
        } else if next || enter {
            if self.typed.windows.is_empty() {
                self.typed.message = Message::Empty;
                self.typed.focus = Some((Field::Windows, false));
            } else {
                self.open(self.setup_page_after(PAGE));
            }
        }
    }

    /// How to get a password that works. Not tested on Windows yet.
    pub(super) fn pin_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect) {
        let Some(chosen) = self.chosen_administrator().cloned() else {
            if self.accounts.is_some() {
                self.close_page();
            }
            return;
        };
        let name = &chosen.name;
        let first = self.take_focus();
        let content = |ui: &mut Ui| {
            heading(ui, "Find or set the Windows password");
            let steps = if chosen.microsoft {
                text_block(
                    ui,
                    regular(
                        &format!(
                            "A PIN is not enough here. {name} is a Microsoft account. If you do \
                             not know its password:"
                        ),
                        16.0,
                    ),
                );
                vec![
                    "Set a new password at account.microsoft.com.".to_owned(),
                    "While this PC is online, sign in to Windows once with that password.".into(),
                    "No field for a password there? Open Settings > Accounts > Sign-in options, \
                     and turn off “For improved security, only allow Windows Hello sign-in for \
                     Microsoft accounts on this device”."
                        .into(),
                    "If it still does not work: in Windows, add a local account with a password, \
                     and make it an administrator. Then choose “Check again” here."
                        .into(),
                ]
            } else {
                text_block(
                    ui,
                    regular(
                        &format!(
                            "A PIN is not enough here. If you do not know the password of {name}, \
                             set a new one."
                        ),
                        16.0,
                    ),
                );
                banner(ui, RED, |ui| {
                    let text = "First know what can be lost: passwords that Windows saved for \
                                this account, and files that Windows encrypted (EFS).";
                    text_block(ui, strong(text, 16.0));
                });
                vec![
                    "Right-click the Start button, and open the entry that ends with “(Admin)”."
                        .to_owned(),
                    format!("Type this, then press Enter:   net user \"{name}\" *"),
                    "Type a new password twice. Windows shows nothing while you type.".into(),
                    "Come back here, and type the new password.".into(),
                ]
            };
            ui.add_space(4.0);
            for (index, step) in steps.iter().enumerate() {
                text_block(ui, regular(&format!("{}.  {step}", index + 1), 16.0));
                ui.add_space(2.0);
            }
        };
        let checking = self.checking_accounts;
        let (mut back, mut again) = (false, false);
        with_footer_buttons(ui, area, footer, content, |ui| {
            let button = Button::new("Back", Look::Main).size(110.0, 46.0).show(ui);
            if first {
                button.request_focus();
            }
            back = button.clicked();
            let text = if checking {
                "Checking…"
            } else {
                "Check again"
            };
            again = Button::new(text, Look::Plain)
                .id("check accounts")
                .size(150.0, 46.0)
                .show(ui)
                .clicked();
        });
        if back {
            self.close_page();
        } else if again {
            self.check_accounts();
        }
    }

    /// Before Rewind is removed.
    pub(super) fn give_back_screen(&mut self, ui: &mut Ui, area: Rect, footer: Rect) {
        if self.take_focus() && self.typed.focus.is_none() {
            self.typed.focus = Some((Field::Original, false));
        }
        let mut enter = false;
        let content = |ui: &mut Ui| {
            heading(ui, "Password for the original Windows");
            self.refused_password(ui);
            let text = "Setup gave this password to accounts of the original Windows. Type it, and \
                        they are as they were before setup.";
            text_block(ui, regular(text, 16.0));
            ui.add_space(6.0);
            enter = self.password_field(ui, Field::Original, "Password", true);
            self.message_line(ui, None);
            text_block(ui, regular(WITHOUT_IT, 16.0));
        };
        let (mut back, mut next, mut unknown) = (false, false, false);
        with_footer_buttons(ui, area, footer, content, |ui| {
            let button = Button::new("Back", Look::Plain).size(110.0, 46.0);
            back = button.show(ui).clicked();
            let button = Button::new("Next", Look::Main).size(140.0, 46.0);
            next = button.show(ui).clicked();
            let button = Button::new("I do not know it", Look::Plain).size(0.0, 46.0);
            unknown = button.show(ui).clicked();
        });
        if back {
            self.close_page();
        } else if unknown {
            self.typed.original.wipe();
            self.open(Page::Confirm(Action::Remove));
        } else if next || enter {
            if self.typed.original.is_empty() {
                self.typed.message = Message::Empty;
                self.typed.focus = Some((Field::Original, false));
            } else {
                self.open(Page::Confirm(Action::Remove));
            }
        }
    }

    /// Whether removing Rewind now would leave a password behind that the owner has not typed.
    pub(super) fn leaves_password(&self, action: Action) -> bool {
        action == Action::Remove
            && self.typed.original.is_empty()
            && self.known().is_some_and(|s| s.original_password_set)
    }

    /// After an unfinished setup is removed.
    pub(super) fn unfinished_is_removed(&mut self, answer: &str) {
        let text = "What setup left behind is removed. You can start setup again.";
        let text = match crate::accounts::who_keeps_it(answer) {
            Some(kept) => format!("{text} {kept}"),
            None => text.into(),
        };
        self.notice = Some(Notice::Done(text));
    }
}

/// Also true if the owner has set a password of his own since setup.
pub(super) const WITHOUT_IT: &str = "Without it, the accounts keep the password that they have now. If you do not know that one \
     either, set a new one in Windows first, while you are signed in. Otherwise nobody can sign in \
     to them after this.";

/// The buttons of a step of setup. Returns which one was clicked.
fn back_and_next(
    ui: &mut Ui,
    area: Rect,
    footer: Rect,
    content: impl FnOnce(&mut Ui),
) -> (bool, bool) {
    let (mut back, mut next) = (false, false);
    with_footer_buttons(ui, area, footer, content, |ui| {
        let button = Button::new("Back", Look::Plain);
        back = button.size(110.0, 46.0).show(ui).clicked();
        let size = vec2(140.0, 46.0);
        let button = Button::new("Next", Look::Main).id("save password");
        next = button.size(size.x, size.y).show(ui).clicked();
    });
    (back, next)
}
