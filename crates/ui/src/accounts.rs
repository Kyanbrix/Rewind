//! The password for the original Windows, which keeps customers out of it. What `rewind.exe` says
//! about the accounts there, and the words for the owner.

use crate::{
    model::{self, Failure, Finished},
    view::PasswordPage,
};
use serde::Deserialize;

/// The exit code of a `rewind.exe` that does not know the command yet.
const NOT_UNDERSTOOD: i32 = 2;

/// Printed by `rewind.exe accounts --json`. The two answers that decide what is asked must be there,
/// or nobody would notice that the original Windows stays open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Accounts {
    /// Without a password. Setup gives them the new one.
    #[serde(default)]
    pub open: Vec<String>,
    /// The account that Windows signs in by itself. Not in the original Windows after setup.
    #[serde(default)]
    pub signs_in: Option<String>,
    /// Setup needs a new password.
    pub ask_new: bool,
    /// The owner has to sign in to one of them, to prove that he can still get in.
    pub ask_current: Vec<Administrator>,
    /// Why setup cannot continue.
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Administrator {
    pub name: String,
    #[serde(default)]
    pub microsoft: bool,
}

/// `None` for an older `rewind.exe`, which leaves the accounts as they are.
pub fn read(done: &Finished) -> Result<Option<Accounts>, Failure> {
    if done.code == Some(NOT_UNDERSTOOD) {
        return Ok(None);
    }
    model::read_answer(
        done,
        "Rewind stopped unexpectedly while it checked the Windows accounts.",
    )
    .map(Some)
}

impl Accounts {
    /// Who gets the new password, and what else changes in the original Windows.
    pub fn changes(&self) -> String {
        let mut text = match &self.open[..] {
            [] => String::new(),
            names => format!("It becomes the Windows password of {} there. ", list(names)),
        };
        if let Some(name) = &self.signs_in {
            text += &format!("The original Windows no longer signs in {name} by itself.");
        }
        text.trim().to_owned()
    }
}

/// "A, B and C"
fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [name] => name.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Setup checks the passwords before it changes anything. This is the page with the one it refused,
/// and whether that password itself is wrong.
pub fn refused_by_setup(message: &str) -> Option<(PasswordPage, bool)> {
    let starts = |words| message.starts_with(words);
    if starts("The new password for the original Windows was not accepted.") {
        Some((PasswordPage::Original, true))
    } else if starts("The Windows password of \"") {
        Some((PasswordPage::SignIn, true))
    } else if starts("Windows does not allow \"") {
        Some((PasswordPage::SignIn, false))
    } else {
        None
    }
}

pub fn refused_by_uninstall(message: &str) -> bool {
    message.starts_with("The password for the original Windows is wrong.")
}

/// The part of the answer that says which accounts keep the password.
pub fn who_keeps_it(message: &str) -> Option<&str> {
    message
        .find("These accounts of Windows keep the password")
        .map(|start| &message[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(code: i32, stdout: &str) -> Finished {
        Finished {
            success: code == 0,
            code: Some(code),
            stdout: stdout.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_answer_is_read() {
        let text = r#"{"open":["Shop"],"signs_in":"Shop","ask_new":true,"ask_current":[{"name":"Owner","microsoft":true}],"problem":null}"#;
        let accounts = read(&answer(0, text)).unwrap().unwrap();
        assert!(accounts.ask_new && accounts.ask_current[0].microsoft);
        assert_eq!(
            accounts.changes(),
            "It becomes the Windows password of Shop there. The original Windows no longer signs \
             in Shop by itself."
        );
    }

    #[test]
    fn an_older_rewind_asks_nothing_and_a_broken_answer_stops() {
        assert_eq!(read(&answer(2, "")), Ok(None));
        // Never taken for "nothing to ask".
        for (code, text) in [(0, "{}"), (0, ""), (1, ""), (0, r#"{"ask_new":true}"#)] {
            assert!(read(&answer(code, text)).is_err(), "{code} {text}");
        }
        let refused =
            r#"{"ok":false,"message":"Run this as an administrator.","will_restart":false}"#;
        let failure = read(&answer(1, refused)).unwrap_err();
        assert_eq!(failure.message, "Run this as an administrator.");
    }

    #[test]
    fn names_are_listed_in_words() {
        let names = ["A", "B", "C"].map(String::from);
        assert_eq!(list(&names), "A, B and C");
        assert_eq!(list(&names[..1]), "A");
        assert_eq!(Accounts::default().changes(), "");
    }

    #[test]
    fn a_refusal_opens_the_page_with_that_password() {
        for (text, page) in [
            (
                r#"The Windows password of "Owner" is wrong. Nothing was changed."#,
                Some((PasswordPage::SignIn, true)),
            ),
            (
                r#"Windows does not allow "Owner" to sign in. The account is locked."#,
                Some((PasswordPage::SignIn, false)),
            ),
            (
                "The new password for the original Windows was not accepted. It is too short.",
                Some((PasswordPage::Original, true)),
            ),
            ("Setup failed and everything was put back: disk", None),
        ] {
            assert_eq!(refused_by_setup(text), page);
        }
    }

    #[test]
    fn the_accounts_that_keep_the_password_are_named() {
        let kept = "These accounts of Windows keep the password: Shop, Owner.";
        assert_eq!(
            who_keeps_it(&format!("Rewind is removed. {kept}")),
            Some(kept)
        );
        assert_eq!(who_keeps_it("Rewind is removed."), None);
    }

    /// What `rewind.exe` prints when passwords for the original Windows are switched off in it.
    #[test]
    fn nothing_to_ask_is_an_answer() {
        let text = r#"{"open":[],"signs_in":null,"ask_new":false,"ask_current":[],"problem":null}"#;
        assert_eq!(read(&answer(0, text)), Ok(Some(Accounts::default())));
    }

    #[test]
    fn a_failed_setup_that_leaves_a_password_is_not_an_unfinished_one() {
        let message = "Setup failed and everything else was put back: The disk is full. These \
                       accounts of Windows keep the password: Shop.";
        assert!(who_keeps_it(message).unwrap().ends_with("Shop."));
        let failure = Failure {
            message: message.into(),
            ..Default::default()
        };
        assert!(!model::leaves_unfinished(&failure));
        assert_eq!(refused_by_setup(message), None);
    }
}
