use crate::accounts::Changed;
use crate::bcd::Menu;
use rewind_core::types::LayerId;
use serde::{Deserialize, Serialize};

/// What `setup` found before it changed anything, so `uninstall` can put it back.
/// Boot entries are not listed: they are always looked up by name, so nothing can go stale.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Boot entry of the Windows that ran setup.
    pub original: String,
    /// Boot entry that was the default.
    pub default: String,
    pub timeout: Option<u32>,
    pub hibernate: bool,
    pub size_gb: u32,
    pub keep_outside: Vec<String>,
    /// Snapshot in use by an unfinished setup.
    pub snapshot: Option<String>,
    /// A copy for `status`, because standard users cannot see the password file.
    pub password_set: bool,
    /// When the original Windows was last wanted, in seconds since 1970. Setup counts.
    #[serde(default)]
    pub original_asked: u64,
    /// Free bytes inside Windows before the thawed changes.
    #[serde(default)]
    pub free_before_thaw: Option<u64>,
    /// The PC starts Rewind. Until then, an owner must uninstall and set up again.
    #[serde(default)]
    pub setup_done: bool,
    /// Sessions take only the space they use. Thawed layers always take their full size, because a
    /// full disk would damage them.
    #[serde(default)]
    pub sessions_grow: bool,
    /// The thawed layer in which a freeze found errors.
    #[serde(default)]
    pub damaged_layer: Option<LayerId>,
    /// `None` if setup left the original Windows as it was.
    #[serde(default)]
    pub accounts: Option<Accounts>,
    /// What the boot menu was. `None` if Rewind has no menu on this PC.
    #[serde(default)]
    pub menu: Option<Menu>,
    /// How customers could get into the original Windows, when a command last looked there. In
    /// full sentences. `None` if it was closed.
    #[serde(default)]
    pub original_open: Option<String>,
}

/// Never a password.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    pub changed: Vec<Changed>,
    pub screen: SignInScreen,
}

/// The settings of Windows for its sign-in screen. `None` is a value that does not exist.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInScreen {
    /// "1" signs in `user` by itself.
    pub automatic: Option<String>,
    /// Windows changes these two when somebody else signs in.
    pub user: Option<String>,
    pub domain: Option<String>,
    /// Shown before anybody signs in.
    pub title: Option<String>,
    pub text: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let config = Config {
            original: "{1}".into(),
            default: "{2}".into(),
            timeout: Some(30),
            hibernate: true,
            size_gb: 64,
            keep_outside: vec!["Games".into()],
            snapshot: None,
            password_set: true,
            original_asked: 1,
            free_before_thaw: Some(5),
            setup_done: true,
            sessions_grow: true,
            damaged_layer: Some(2),
            accounts: Some(Accounts {
                changed: vec![Changed {
                    name: "Shop".into(),
                    at: Some(3),
                }],
                screen: SignInScreen {
                    automatic: Some("1".into()),
                    ..Default::default()
                },
            }),
            menu: Some(Menu::default()),
            original_open: Some("open".into()),
        };
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }
}
