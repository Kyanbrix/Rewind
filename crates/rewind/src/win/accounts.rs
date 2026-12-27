//! The accounts of the original Windows, its automatic sign-in and the text on its sign-in screen.

use super::registry::{self, SignInScreen};
use super::{Booted, locate, log, now};
use crate::accounts::{self, Account, Answer, Changed, SignIn, Windows, same_time};
use crate::cli::WAY_OUT;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::c_void;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCOUNT_DISABLED, ERROR_ACCOUNT_EXPIRED, ERROR_ACCOUNT_LOCKED_OUT,
    ERROR_ACCOUNT_RESTRICTION, ERROR_INVALID_LOGON_HOURS, ERROR_LOGON_FAILURE,
    ERROR_LOGON_TYPE_NOT_GRANTED, ERROR_PASSWORD_EXPIRED, ERROR_PASSWORD_MUST_CHANGE, HANDLE,
    WIN32_ERROR,
};
use windows::Win32::NetworkManagement::NetManagement::*;
use windows::Win32::Security::{LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, LogonUserW};
use windows::core::{PCWSTR, PWSTR, w};
use zeroize::Zeroizing;

pub struct Local;

/// Freed when dropped.
struct Buffer(*mut u8);

impl Buffer {
    /// `T` is the type that Windows returns for the question.
    fn first<T>(&self) -> Option<&T> {
        unsafe { self.0.cast::<T>().as_ref() }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { NetApiBufferFree(Some(self.0.cast())) };
    }
}

/// Overwritten when it is no longer needed, because it can be a password.
fn wide(text: &str) -> Zeroizing<Vec<u16>> {
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() + 1));
    out.extend(text.encode_utf16().chain([0]));
    out
}

fn pointer(text: &[u16]) -> PCWSTR {
    PCWSTR(text.as_ptr())
}

fn check(code: u32) -> Result<()> {
    const TOO_SHORT: u32 = NERR_PasswordTooShort;
    const TOO_SIMPLE: u32 = NERR_PasswordNotComplexEnough;
    match code {
        0 => Ok(()),
        TOO_SHORT => bail!("The rules of this Windows want a longer password."),
        TOO_SIMPLE => bail!(
            "The rules of this Windows want a password with capital letters, small letters, and digits or signs."
        ),
        _ => Err(windows::core::Error::from(WIN32_ERROR(code).to_hresult()).into()),
    }
}

fn ask(name: &str, level: u32) -> Result<Buffer> {
    let (name, mut buffer) = (wide(name), Buffer(std::ptr::null_mut()));
    check(unsafe { NetUserGetInfo(None, pointer(&name), level, &mut buffer.0) })?;
    Ok(buffer)
}

fn names() -> Result<Vec<String>> {
    let (mut buffer, mut count, mut total) = (Buffer(std::ptr::null_mut()), 0, 0);
    let filter = FILTER_NORMAL_ACCOUNT;
    let (all, list) = (MAX_PREFERRED_LENGTH, &mut buffer.0);
    check(unsafe { NetUserEnum(None, 0, filter, list, all, &mut count, &mut total, None) })?;
    if count == 0 {
        return Ok(vec![]);
    }
    let users = unsafe { std::slice::from_raw_parts(buffer.0.cast::<USER_INFO_0>(), count as _) };
    let names = users.iter().map(|u| unsafe { u.usri0_name.to_string() });
    Ok(names.collect::<Result<_, _>>()?)
}

/// `None` for an account that is turned off.
fn read(name: String, limit: u32) -> Result<Option<Account>> {
    let show = || format!("Could not read the account \"{name}\"");
    let answer = ask(&name, 4).with_context(show)?;
    let user = answer.first::<USER_INFO_4>().with_context(show)?;
    let has = |flag: USER_ACCOUNT_FLAGS| user.usri4_flags.0 & flag.0 != 0;
    if has(UF_ACCOUNTDISABLE) {
        return Ok(None);
    }
    let online = ask(&name, 24).with_context(show)?;
    let online = online.first::<USER_INFO_24>().with_context(show)?;
    let account = Account {
        administrator: user.usri4_priv == USER_PRIV_ADMIN,
        microsoft: online.usri24_internet_identity.as_bool(),
        fixed: has(UF_PASSWD_CANT_CHANGE),
        changed_at: now()?.saturating_sub(user.usri4_password_age.into()),
        can_try: !has(UF_LOCKOUT)
            && (limit == 0 || user.usri4_bad_pw_count.saturating_add(1) < limit),
        name,
    };
    Ok(Some(account))
}

impl Windows for Local {
    fn accounts(&self) -> Result<Vec<Account>> {
        let mut buffer = Buffer(std::ptr::null_mut());
        check(unsafe { NetUserModalsGet(None, 3, &mut buffer.0) })
            .context("Could not read the rules for passwords")?;
        let rules = buffer.first::<USER_MODALS_INFO_3>();
        let limit = rules
            .context("Windows gave no answer")?
            .usrmod3_lockout_threshold;
        let names = names().context("Could not list the accounts of this Windows")?;
        let accounts = names.into_iter().map(|name| read(name, limit));
        accounts.filter_map(Result::transpose).collect()
    }

    fn sign_in(&self, name: &str, password: &str) -> SignIn {
        let (name, password, mut token) = (wide(name), wide(password), HANDLE::default());
        let result = unsafe {
            LogonUserW(
                pointer(&name),
                w!("."),
                pointer(&password),
                LOGON32_LOGON_INTERACTIVE,
                LOGON32_PROVIDER_DEFAULT,
                &mut token,
            )
        };
        let Err(e) = result else {
            let _ = unsafe { CloseHandle(token) };
            return SignIn::Right;
        };
        let why = match WIN32_ERROR::from_error(&e) {
            Some(ERROR_LOGON_FAILURE) => return SignIn::Wrong,
            // Windows checks the password first, and then refuses an empty one here.
            Some(ERROR_ACCOUNT_RESTRICTION) if password.len() == 1 => return SignIn::Right,
            Some(ERROR_ACCOUNT_LOCKED_OUT) => {
                "The account is locked after too many wrong passwords. Wait, then try again."
            }
            Some(ERROR_ACCOUNT_DISABLED) => "The account is turned off.",
            Some(ERROR_ACCOUNT_EXPIRED) => "The account has expired.",
            Some(ERROR_PASSWORD_EXPIRED | ERROR_PASSWORD_MUST_CHANGE) => {
                "The password has expired. Sign in once and set a new one."
            }
            Some(ERROR_INVALID_LOGON_HOURS) => "The account is not allowed at this time.",
            Some(ERROR_LOGON_TYPE_NOT_GRANTED) => "The account may not sign in at this PC.",
            _ => return SignIn::Refused(format!("Windows says: {}", e.message())),
        };
        SignIn::Refused(why.into())
    }

    /// Every wrong try counts for Windows, so the answer is kept until Windows stops.
    fn is_open(&self, account: &Account) -> Result<bool> {
        if let Some(open) = known(account) {
            return Ok(open);
        }
        let open = self.sign_in(&account.name, "") == SignIn::Right;
        registry::note_running(
            &note(&account.name),
            &format!("{} {open}", account.changed_at),
        )?;
        Ok(open)
    }

    fn change(&self, user: &str, old: &str, new: &str) -> Result<()> {
        let is_empty = new.is_empty();
        // Without the name of this PC, Windows asks the domain of the account that runs this, which
        // can be the one for Microsoft accounts.
        let pc = wide(&registry::computer_name().context("This PC has no name")?);
        let [name, old, new] = [user, old, new].map(wide);
        let [pc, name, old, new] = [&pc, &name, &old, &new].map(|text| pointer(text));
        let changed = check(unsafe { NetUserChangePassword(pc, name, old, new) });
        if let Err(e) = &changed {
            log::note(&format!(
                "The password of \"{user}\" was not changed: {e:#}"
            ));
        }
        changed?;
        if let Ok(now) = now() {
            // An answer from a moment ago would still count, because the times are so close.
            let _ = registry::note_running(&note(user), &format!("{now} {is_empty}"));
        }
        registry::flush_accounts()
    }

    fn check_rules(&self, new: &str) -> Result<()> {
        // LogonUser takes no more.
        ensure!(new.encode_utf16().count() <= 127, "It is too long.");
        let mut new = wide(new);
        let mut input = NET_VALIDATE_PASSWORD_RESET_INPUT_ARG {
            ClearPassword: PWSTR(new.as_mut_ptr()),
            ..Default::default()
        };
        let mut output: *mut c_void = std::ptr::null_mut();
        let (input, null) = ((&raw mut input).cast(), std::ptr::null_mut());
        check(unsafe {
            NetValidatePasswordPolicy(None, null, NetValidatePasswordReset, input, &mut output)
        })?;
        let status = unsafe { output.cast::<NET_VALIDATE_OUTPUT_ARG>().as_ref() };
        let status = status.map(|output| output.ValidationStatus);
        unsafe { NetValidatePasswordPolicyFree(&mut output) };
        check(status.context("Windows gave no answer")?)
    }
}

fn note(name: &str) -> String {
    format!("Account {name}")
}

fn known(account: &Account) -> Option<bool> {
    let text = registry::running(&note(&account.name))?;
    let (changed_at, open) = text.split_once(' ')?;
    same_time(changed_at.parse().ok()?, account.changed_at).then_some(open == "true")
}

/// For `rewind accounts`. Changes nothing.
pub fn read_all() -> Result<Answer> {
    if !WAY_OUT {
        return Ok(Answer::default());
    }
    if locate()?.1 != Booted::Original {
        bail!("This works only in the original Windows.");
    }
    accounts::look(&Local, registry::signs_in())
}

/// What `status` says about an original Windows that customers can get into. Every account may ask,
/// so it only knows what an administrator's command found out in this run of Windows.
pub fn open_text() -> Option<String> {
    open_accounts().map(|text| {
        format!("{text} Customers can use this Windows, which is not protected. Give every account a password and turn automatic sign-in off.")
    })
}

/// The same after asking Windows about every account. For an administrator's command.
pub fn look_again() -> Result<Option<String>> {
    for account in Local.accounts()? {
        if !account.microsoft && account.can_try {
            Local.is_open(&account)?;
        }
    }
    Ok(open_accounts())
}

fn open_accounts() -> Option<String> {
    let mut text = String::new();
    if let Some(name) = registry::signs_in() {
        text = format!("The original Windows signs in \"{name}\" by itself.");
    }
    let open = Local.accounts().unwrap_or_default().into_iter();
    let open: Vec<_> = open
        .filter(|a| known(a) == Some(true))
        .map(|a| a.name)
        .collect();
    if !open.is_empty() {
        text += &format!(" These accounts have no password: {}.", open.join(", "));
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.into())
}

const NOTICE: [&str; 2] = [
    "Original Windows",
    "This is the original Windows. It is not for customers. Restart this PC. If this screen comes back, call the owner.",
];

/// Closes this Windows for customers. `save` gets everything that uninstall needs, before the first
/// change and after each one.
pub fn protect(
    open: &[String],
    new: Option<&str>,
    mut save: impl FnMut(&[Changed], &SignInScreen) -> Result<()>,
) -> Result<()> {
    let before = registry::sign_in_screen();
    save(&[], &before)?;
    if !open.is_empty() {
        let new = new.context("There is no password for the original Windows")?;
        accounts::protect(&Local, open, new, |list| save(list, &before))?;
    }
    let mut closed = before;
    closed.automatic = closed.automatic.map(|_| "0".into());
    [closed.title, closed.text] = NOTICE.map(|text| Some(text.into()));
    registry::set_sign_in_screen(&closed)
}

/// Returns the accounts that keep a password.
pub fn release(
    list: &[Changed],
    before: &SignInScreen,
    password: Option<&str>,
) -> Result<Vec<String>> {
    let keep = accounts::release(&Local, list, password)?;
    let mut before = before.clone();
    if before.user.as_ref().is_some_and(|user| keep.contains(user)) {
        // It would fail at every start, because Windows knows no password for it.
        before.automatic = before.automatic.map(|_| "0".into());
        log::note("Automatic sign-in stays off, because its account keeps the password");
    }
    registry::set_sign_in_screen(&before)?;
    Ok(keep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::native;

    const NAME: &str = "RewindTest";
    const NEW: &str = "Paper note 7";

    fn account() -> Account {
        let mut all = Local.accounts().unwrap().into_iter();
        all.find(|a| a.name == NAME).unwrap()
    }

    /// Also changes the sign-in screen and puts it back. Needs administrator rights.
    #[test]
    #[ignore = "adds an account to this Windows for a moment"]
    fn an_account_gets_a_password_and_loses_it() {
        let _ = native("net.exe", &["user", NAME, "/delete"]);
        native("net.exe", &["user", NAME, "/add"]).unwrap();
        let before = registry::sign_in_screen();
        let result = std::panic::catch_unwind(|| {
            println!("1. {:?}", account());
            println!("2. Empty password: {:?}", Local.sign_in(NAME, ""));
            println!("3. Wrong password: {:?}", Local.sign_in(NAME, "wrong"));
            assert!(Local.is_open(&account()).unwrap());
            println!("4. Rules for a short one: {:?}", Local.check_rules("a"));
            Local.check_rules(NEW).unwrap();

            println!(
                "5. Signs in by itself: {:?}, first {before:?}",
                registry::signs_in()
            );
            let mut saved = (vec![], SignInScreen::default());
            protect(&[NAME.into()], Some(NEW), |list, screen| {
                saved = (list.to_vec(), screen.clone());
                Ok(())
            })
            .unwrap();
            println!("6. Saved: {:?}", saved.0);
            println!("7. Now: {:?}", registry::sign_in_screen());
            assert!(registry::signs_in().is_none());
            assert_eq!(Local.sign_in(NAME, NEW), SignIn::Right);
            assert!(!Local.is_open(&account()).unwrap());
            assert!(same_time(saved.0[0].at.unwrap(), account().changed_at));

            assert!(accounts::check_known(&Local, &saved.0, "wrong one").is_err());
            accounts::check_known(&Local, &saved.0, NEW).unwrap();
            // The second time as after a power cut.
            for _ in 0..2 {
                let keep = release(&saved.0, &saved.1, Some(NEW)).unwrap();
                if !keep.is_empty() {
                    println!("8. Why: {:?}", Local.change(NAME, NEW, ""));
                }
                assert!(keep.is_empty(), "{keep:?}");
            }
            assert_eq!(Local.sign_in(NAME, ""), SignIn::Right);
            assert_eq!(registry::sign_in_screen(), before);
        });
        // Also after a failure.
        let screen = registry::set_sign_in_screen(&before);
        native("net.exe", &["user", NAME, "/delete"]).unwrap();
        screen.unwrap();
        assert_eq!(registry::sign_in_screen(), before);
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}
