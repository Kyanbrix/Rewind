use serde::{Deserialize, Serialize};

/// What `setup` found before it changed anything, so `uninstall` can put it back.
/// Boot entries are not listed: they are always looked up by name, so nothing can go stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        };
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }
}
