//! Keeps customers out of the original Windows: which of its accounts get a password, and how that is
//! taken back. No Windows calls.

use crate::password::{self, Secret};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// An enabled account of this Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub administrator: bool,
    /// Signs in with a Microsoft account.
    pub microsoft: bool,
    /// Windows refuses every change of its password.
    pub fixed: bool,
    /// When its password was last changed, in seconds since 1970.
    pub changed_at: u64,
    /// One more wrong password would not lock it.
    pub can_try: bool,
}

/// What Windows says about a name and a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    Right,
    Wrong,
    /// Another reason, in a full sentence. The password can be right.
    Refused(String),
}

/// What this needs from Windows.
pub trait Windows {
    fn accounts(&self) -> Result<Vec<Account>>;
    fn sign_in(&self, name: &str, password: &str) -> SignIn;
    /// Whether an empty password is right. Asks Windows only once for each password.
    fn is_open(&self, account: &Account) -> Result<bool>;
    /// Needs the old password, so that nothing the account has encrypted is lost.
    fn change(&self, name: &str, old: &str, new: &str) -> Result<()>;
    /// Fails if the rules of this Windows do not allow the password.
    fn check_rules(&self, new: &str) -> Result<()>;
}

/// The answer of `rewind accounts`, for the setup page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Answer {
    /// Accounts without a password.
    pub open: Vec<String>,
    /// The account that Windows signs in by itself.
    pub signs_in: Option<String>,
    pub ask_new: bool,
    /// The owner proves with one of them that he can still get in.
    pub ask_current: Vec<Administrator>,
    /// Why setup cannot continue.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Administrator {
    pub name: String,
    pub microsoft: bool,
}

pub fn look(windows: &impl Windows, signs_in: Option<String>) -> Result<Answer> {
    let mut answer = Answer {
        signs_in,
        ..Answer::default()
    };
    let mut owner_gets_in = false;
    for account in windows.accounts()? {
        let name = account.name.clone();
        if !account.microsoft && !account.can_try {
            answer.problem = Some(format!(
                "Rewind cannot check whether \"{name}\" has a password, because Windows could lock the account. Sign in to it once, then check again."
            ));
        } else if !account.microsoft && windows.is_open(&account)? {
            if account.fixed {
                answer.problem = Some(format!(
                    "\"{name}\" has no password and is not allowed to get one. Allow it to change its password in Windows, or turn the account off."
                ));
            }
            owner_gets_in |= account.administrator;
            answer.open.push(name);
        } else if account.administrator {
            answer.ask_current.push(Administrator {
                name,
                microsoft: account.microsoft,
            });
        }
    }
    answer.ask_new = !answer.open.is_empty();
    if owner_gets_in {
        answer.ask_current.clear();
    } else if answer.ask_current.is_empty() && answer.problem.is_none() {
        answer.problem = Some(
            "This Windows has no administrator account that can sign in. Rewind needs one, or nobody could get into the original Windows again.".into(),
        );
    }
    Ok(answer)
}

/// What setup was given for the original Windows.
pub struct Given {
    pub new: Option<Secret>,
    /// An administrator and his present password.
    pub current: Option<(String, Secret)>,
}

/// Before setup changes anything. `rewind-ui.exe` looks for the first words of these errors.
pub fn check(windows: &impl Windows, answer: &Answer, given: &Given, rewind: &str) -> Result<()> {
    if let Some(problem) = &answer.problem {
        bail!("{problem}");
    }
    if answer.ask_new {
        let refused = "The new password for the original Windows was not accepted.";
        let Some(new) = &given.new else {
            bail!(
                "{refused} These accounts have no password and need one: {}.",
                answer.open.join(", ")
            );
        };
        if new.as_str() == rewind {
            bail!("{refused} It must not be the Rewind password.");
        }
        if let Err(e) = password::check_new(new).and_then(|()| windows.check_rules(new)) {
            bail!("{refused} {e:#}");
        }
    }
    if answer.ask_current.is_empty() {
        return Ok(());
    }
    let asked = given.current.as_ref();
    let Some((name, password)) =
        asked.filter(|(name, _)| answer.ask_current.iter().any(|a| a.name == *name))
    else {
        let names: Vec<_> = answer.ask_current.iter().map(|a| &a.name[..]).collect();
        bail!(
            "Rewind must check first that you can sign in to the original Windows. Choose one of these accounts with --check-account and give its password: {}.",
            names.join(", ")
        );
    };
    match windows.sign_in(name, password) {
        SignIn::Right => Ok(()),
        SignIn::Wrong => bail!("The Windows password of \"{name}\" is wrong."),
        SignIn::Refused(why) => bail!("Windows does not allow \"{name}\" to sign in. {why}"),
    }
}

/// An account that got the password for the original Windows, or was about to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    pub name: String,
    /// `None` until it is done. The power can go right after it was done.
    pub at: Option<u64>,
}

/// `save` gets the list before the first change, and after each one.
pub fn protect(
    windows: &impl Windows,
    open: &[String],
    new: &str,
    mut save: impl FnMut(&[Changed]) -> Result<()>,
) -> Result<()> {
    let list = open.iter().map(|name| Changed {
        name: name.clone(),
        at: None,
    });
    let mut list: Vec<_> = list.collect();
    save(&list)?;
    for n in 0..list.len() {
        let name = list[n].name.clone();
        windows
            .change(&name, "", new)
            .with_context(|| format!("Could not give \"{name}\" a password"))?;
        let accounts = windows.accounts()?;
        list[n].at = accounts
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.changed_at);
        save(&list)?;
    }
    Ok(())
}

/// What `uninstall` can do with one account.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Now {
    /// Has no password, or does not exist any more.
    Done,
    /// The owner gave it another password since then.
    Other,
    /// Has the password of setup, or Rewind cannot tell.
    Ours,
}

fn now(windows: &impl Windows, accounts: &[Account], changed: &Changed) -> Result<Now> {
    let Some(account) = accounts.iter().find(|a| a.name == changed.name) else {
        return Ok(Now::Done);
    };
    Ok(match changed.at {
        Some(at) if same_time(at, account.changed_at) => Now::Ours,
        _ if account.can_try && windows.is_open(account)? => Now::Done,
        Some(_) => Now::Other,
        None => Now::Ours,
    })
}

/// Windows tells how many seconds ago it was, so asking twice can differ a little.
pub fn same_time(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= 3
}

/// Before `uninstall` changes anything. `rewind-ui.exe` looks for the first words.
pub fn check_known(windows: &impl Windows, list: &[Changed], password: &str) -> Result<()> {
    let accounts = windows.accounts()?;
    for changed in list {
        if now(windows, &accounts, changed)? != Now::Ours {
            continue;
        }
        match windows.sign_in(&changed.name, password) {
            // One is enough, because all got the same.
            SignIn::Right => return Ok(()),
            SignIn::Wrong => {
                bail!("The password for the original Windows is wrong. Nothing was changed.")
            }
            SignIn::Refused(_) => {}
        }
    }
    Ok(())
}

fn is_open_now(windows: &impl Windows, accounts: &[Account], name: &str) -> Result<bool> {
    let account = accounts.iter().find(|a| a.name == name && a.can_try);
    account.map_or(Ok(false), |account| windows.is_open(account))
}

/// Takes the password away again. Returns the accounts that keep one. Can be repeated.
pub fn release(
    windows: &impl Windows,
    list: &[Changed],
    password: Option<&str>,
) -> Result<Vec<String>> {
    let accounts = windows.accounts()?;
    let mut keep = vec![];
    for changed in list {
        let is_free = match now(windows, &accounts, changed)? {
            Now::Done => true,
            Now::Other => false,
            Now::Ours => match password {
                Some(password) if windows.change(&changed.name, password, "").is_ok() => true,
                // An earlier try can have done it only a moment after setup.
                Some(_) => is_open_now(windows, &accounts, &changed.name)?,
                None => false,
            },
        };
        if !is_free {
            keep.push(changed.name.clone());
        }
    }
    Ok(keep)
}

/// `rewind-ui.exe` looks for this sentence, at the end of a message.
pub fn kept(names: &[String]) -> String {
    match names {
        [] => String::new(),
        _ => format!(
            " These accounts of Windows keep the password: {}.",
            names.join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const NEW: &str = "paper note";

    /// Name, password, administrator.
    struct Fake {
        accounts: RefCell<Vec<(Account, String)>>,
        clock: RefCell<u64>,
        /// The power goes after this many changes.
        cut_after: RefCell<Option<u32>>,
    }

    fn fake(accounts: &[(&str, &str, bool)]) -> Fake {
        let accounts = accounts.iter().map(|&(name, password, administrator)| {
            let account = Account {
                name: name.into(),
                administrator,
                microsoft: false,
                fixed: false,
                changed_at: 100,
                can_try: true,
            };
            (account, password.to_string())
        });
        Fake {
            accounts: RefCell::new(accounts.collect()),
            clock: RefCell::new(1000),
            cut_after: RefCell::new(None),
        }
    }

    impl Fake {
        fn passwords(&self) -> Vec<String> {
            self.accounts.borrow().iter().map(|a| a.1.clone()).collect()
        }

        fn set(&self, n: usize, change: impl FnOnce(&mut Account)) {
            change(&mut self.accounts.borrow_mut()[n].0);
        }

        fn protect(&self) -> (Vec<Changed>, Result<()>) {
            let answer = look(self, None).unwrap();
            let mut saved = vec![];
            let result = protect(self, &answer.open, NEW, |list| {
                saved = list.to_vec();
                Ok(())
            });
            (saved, result)
        }
    }

    impl Windows for Fake {
        fn accounts(&self) -> Result<Vec<Account>> {
            Ok(self.accounts.borrow().iter().map(|a| a.0.clone()).collect())
        }

        fn sign_in(&self, name: &str, password: &str) -> SignIn {
            let accounts = self.accounts.borrow();
            let (account, right) = accounts.iter().find(|a| a.0.name == name).unwrap();
            match right == password {
                _ if !account.can_try => SignIn::Refused("The account is locked.".into()),
                true => SignIn::Right,
                false => SignIn::Wrong,
            }
        }

        fn is_open(&self, account: &Account) -> Result<bool> {
            assert!(account.can_try && !account.microsoft, "{}", account.name);
            Ok(self.sign_in(&account.name, "") == SignIn::Right)
        }

        fn change(&self, name: &str, old: &str, new: &str) -> Result<()> {
            let mut cut = self.cut_after.borrow_mut();
            if cut.as_ref() == Some(&0) {
                bail!("cut");
            }
            let mut accounts = self.accounts.borrow_mut();
            let (account, password) = accounts.iter_mut().find(|a| a.0.name == name).unwrap();
            if password != old {
                bail!("wrong password");
            }
            *self.clock.borrow_mut() += 60;
            account.changed_at = *self.clock.borrow();
            *password = new.into();
            *cut = cut.map(|n| n - 1);
            Ok(())
        }

        fn check_rules(&self, new: &str) -> Result<()> {
            if new.contains("weak") {
                bail!("It is not complex enough.");
            }
            Ok(())
        }
    }

    fn given(new: &str, current: Option<(&str, &str)>) -> Given {
        Given {
            new: (!new.is_empty()).then(|| Secret::new(new.into())),
            current: current.map(|(name, p)| (name.into(), Secret::new(p.into()))),
        }
    }

    #[test]
    fn asks_only_for_what_is_needed() {
        // One administrator without a password: he gets the new one, and that is proof enough.
        let one = look(&fake(&[("Shop", "", true)]), Some("Shop".into())).unwrap();
        assert!(one.ask_new && one.ask_current.is_empty() && one.problem.is_none());
        assert_eq!(one.open, ["Shop"]);

        let two = look(&fake(&[("Shop", "", false), ("Owner", "x", true)]), None).unwrap();
        assert!(two.ask_new && two.problem.is_none());
        assert_eq!(two.ask_current[0].name, "Owner");

        let closed = look(&fake(&[("Owner", "x", true)]), None).unwrap();
        assert!(!closed.ask_new && closed.ask_current.len() == 1);

        let nobody = look(&fake(&[("Shop", "", false)]), None).unwrap();
        assert!(nobody.problem.unwrap().contains("no administrator account"));
    }

    #[test]
    fn never_tries_what_could_lock_an_account() {
        let windows = fake(&[("Shop", "", true)]);
        windows.set(0, |a| a.can_try = false);
        let answer = look(&windows, None).unwrap();
        assert!(answer.problem.unwrap().contains("could lock"));
        // An online account always has a password.
        windows.set(0, |a| a.microsoft = true);
        let answer = look(&windows, None).unwrap();
        assert!(answer.problem.is_none() && answer.ask_current[0].microsoft);
    }

    #[test]
    fn an_account_that_cannot_change_its_password_stops_setup() {
        let windows = fake(&[("Shop", "", true)]);
        windows.set(0, |a| a.fixed = true);
        let answer = look(&windows, None).unwrap();
        assert!(answer.problem.unwrap().starts_with("\"Shop\""));
    }

    #[test]
    fn the_answer_has_all_fields() {
        let text = serde_json::to_string(&Answer::default()).unwrap();
        assert_eq!(
            text,
            r#"{"open":[],"signs_in":null,"ask_new":false,"ask_current":[],"problem":null}"#
        );
    }

    #[test]
    fn setup_refuses_before_it_changes_anything() {
        let windows = fake(&[("Shop", "", false), ("Owner", "x", true)]);
        let answer = look(&windows, None).unwrap();
        let refuse = |new: &str, current| {
            let error = check(&windows, &answer, &given(new, current), "rewind password");
            error.unwrap_err().to_string()
        };
        let new = "The new password for the original Windows was not accepted.";
        for bad in ["", "short", "rewind password", "a weak one"] {
            let error = refuse(bad, Some(("Owner", "x")));
            assert!(error.starts_with(new), "{bad}: {error}");
        }
        assert!(refuse(NEW, None).ends_with("Owner."));
        // Not an administrator.
        assert!(refuse(NEW, Some(("Shop", ""))).contains("--check-account"));
        assert_eq!(
            refuse(NEW, Some(("Owner", "y"))),
            "The Windows password of \"Owner\" is wrong."
        );
        windows.set(1, |a| a.can_try = false);
        assert_eq!(
            refuse(NEW, Some(("Owner", "x"))),
            "Windows does not allow \"Owner\" to sign in. The account is locked."
        );
        windows.set(1, |a| a.can_try = true);
        check(&windows, &answer, &given(NEW, Some(("Owner", "x"))), "r").unwrap();
        assert_eq!(windows.passwords(), ["", "x"]);
    }

    #[test]
    fn only_open_accounts_change_and_all_come_back() {
        let windows = fake(&[
            ("Shop", "", false),
            ("Owner", "x", true),
            ("Guest", "", false),
        ]);
        let (list, result) = windows.protect();
        result.unwrap();
        assert_eq!(windows.passwords(), [NEW, "x", NEW]);
        check_known(&windows, &list, NEW).unwrap();
        assert!(release(&windows, &list, Some(NEW)).unwrap().is_empty());
        assert_eq!(windows.passwords(), ["", "x", ""]);
        // Again, after a cut.
        check_known(&windows, &list, NEW).unwrap();
        assert!(release(&windows, &list, Some(NEW)).unwrap().is_empty());
    }

    #[test]
    fn the_password_can_go_again_within_the_same_second() {
        let windows = fake(&[("Shop", "", true)]);
        let (list, _) = windows.protect();
        for _ in 0..2 {
            assert!(release(&windows, &list, Some(NEW)).unwrap().is_empty());
            assert_eq!(windows.passwords(), [""]);
            windows.set(0, |a| a.changed_at = list[0].at.unwrap());
        }
        // Not with a wrong password.
        let (list, _) = windows.protect();
        let keep = release(&windows, &list, Some("wrong")).unwrap();
        assert_eq!((keep.len(), windows.passwords()), (1, vec![NEW.into()]));
    }

    #[test]
    fn a_cut_anywhere_can_be_undone() {
        for cut in 0..=2 {
            // Before or after the note that a change is done.
            for noted in [true, false] {
                let windows = fake(&[("A", "", true), ("B", "", false)]);
                windows.cut_after.replace(Some(cut));
                let (mut list, result) = windows.protect();
                assert_eq!(result.is_err(), cut < 2);
                if !noted && let Some(last) = list.iter_mut().rfind(|c| c.at.is_some()) {
                    last.at = None;
                }
                windows.cut_after.replace(None);
                check_known(&windows, &list, NEW).unwrap();
                assert!(release(&windows, &list, Some(NEW)).unwrap().is_empty());
                assert_eq!(windows.passwords(), ["", ""], "{cut} {noted}");
            }
        }
    }

    #[test]
    fn a_wrong_or_missing_password_locks_nobody_out() {
        let windows = fake(&[("Shop", "", false), ("Boss", "", true)]);
        let (list, _) = windows.protect();
        let error = check_known(&windows, &list, "wrong").unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("The password for the original Windows is wrong.")
        );
        let keep = release(&windows, &list, None).unwrap();
        assert_eq!(
            kept(&keep),
            " These accounts of Windows keep the password: Shop, Boss."
        );
        assert_eq!(windows.passwords(), [NEW, NEW]);
        assert_eq!(kept(&[]), "");
    }

    #[test]
    fn a_password_that_the_owner_set_since_then_stays() {
        let windows = fake(&[("Shop", "", false), ("Boss", "", true)]);
        let (list, _) = windows.protect();
        windows.change("Shop", NEW, "his own").unwrap();
        check_known(&windows, &list, NEW).unwrap();
        assert_eq!(release(&windows, &list, Some(NEW)).unwrap(), ["Shop"]);
        assert_eq!(windows.passwords(), ["his own", ""]);
        // Deleted since then.
        windows.accounts.borrow_mut().remove(0);
        assert!(release(&windows, &list, Some(NEW)).unwrap().is_empty());
    }
}
