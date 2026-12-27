//! Decisions about whether this PC can be set up. No Windows calls.

use crate::config::{Accounts, Config};
use crate::vhdx::MUCH;
use anyhow::{Context, Result, bail};
use rewind_core::status::{Protection, Status};
use rewind_core::types::{BootTarget, Booted, Mode, State};
use std::time::Duration;

pub const GB: u64 = 1 << 30;

#[derive(Debug, Clone)]
pub struct Facts {
    pub build: u32,
    pub edition: String,
    pub architecture: String,
    pub uefi: bool,
    pub file_system: String,
    /// `ConversionStatus` of Win32_EncryptableVolume. 0 is fully decrypted, `None` is unknown.
    pub encryption: Option<u32>,
    pub free: u64,
    /// Rough size of what would be copied.
    pub data: u64,
    pub size_gb: u32,
    /// How much more the page file can take.
    pub page_file: u64,
}

const NOT_ON_WINDOWS_11: &str =
    "Rewind is not tested on Windows 11 yet. Use it only on Windows 10 for now.";

/// Reasons setup must not start.
pub fn blockers(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    if f.build < 19041 {
        out.push(format!(
            "Windows 10 version 2004 or later is needed. This is build {}.",
            f.build
        ));
    }
    // The only place that refuses Windows 11. A PC can get it while it is thawed, so no other
    // command may.
    if is_windows_11(f.build) {
        out.push(NOT_ON_WINDOWS_11.into());
    }
    if !f.architecture.eq_ignore_ascii_case("AMD64") {
        out.push(format!(
            "A 64-bit Intel or AMD Windows is needed. This is {}.",
            f.architecture
        ));
    }
    if is_home(&f.edition) {
        out.push(
            "Windows Home is reported not to start from a virtual disk. Pro or higher is needed."
                .into(),
        );
    }
    if !f.uefi {
        out.push("The PC must start in UEFI mode, not legacy BIOS mode.".into());
    }
    if !f.file_system.eq_ignore_ascii_case("NTFS") {
        out.push(format!(
            "The Windows drive must be NTFS. It is {}.",
            f.file_system
        ));
    }
    if f.encryption.is_some_and(|status| status != 0) {
        out.push("Turn off BitLocker or device encryption and wait until it has finished.".into());
    }
    if f.free < setup_space(f.data, f.size_gb, f.page_file) {
        out.push(no_room(f));
    }
    if f.data > u64::from(f.size_gb) * GB {
        out.push(format!(
            "This Windows has about {} GB of files, too many for a {} GB disk. Use --keep-outside for game folders, or a larger --size-gb.",
            f.data / GB,
            f.size_gb
        ));
    }
    out
}

fn no_room(f: &Facts) -> String {
    let need = |size| setup_space(f.data, size, f.page_file).div_ceil(GB);
    let mut text = format!(
        "{} GB of free space is needed for a {} GB disk, because a power cut can leave two of them. There are {} GB.",
        need(f.size_gb),
        f.size_gb,
        f.free / GB
    );
    let size = sensible_size(f.data);
    if size < f.size_gb {
        let left = u64::from(size).saturating_sub(f.data.div_ceil(GB));
        text += &if f.free >= setup_space(f.data, size, f.page_file) {
            format!(
                " A smaller disk fits: --size-gb {size}. It leaves {left} GB for Windows updates and new programs."
            )
        } else {
            format!(
                " Even a {size} GB disk, the smallest that leaves room for Windows updates, needs {} GB. Free some space, or keep game folders outside.",
                need(size)
            )
        };
    }
    text
}

/// Free space that the next starts take from the real disk.
///
/// Windows grows the disk it starts from to its full size, and stops with bug check 0x136 when it
/// cannot. A normal shutdown gives back what was not used. After a power cut the old disk stays
/// full while the next one grows, until the service replaces it. Measured on Windows 10 19045.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    pub restart: u64,
    pub power_cut: u64,
    pub kept: Option<Kept>,
}

/// Bytes that locked layers hold without using them. That happens when the power goes while Windows
/// shuts down after a freeze.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kept {
    pub bytes: u64,
    /// Whether "Undo last update" would give all of it back.
    pub in_last: bool,
}

impl Kept {
    /// `None` for what a healthy layer can have too. The newest layer comes first.
    pub fn new(layers: &[u64], is_frozen: bool) -> Option<Kept> {
        let bytes: u64 = layers.iter().filter(|bytes| **bytes >= MUCH).sum();
        (bytes > 0).then(|| Kept {
            bytes,
            in_last: is_frozen && layers.len() > 1 && layers[0] >= bytes,
        })
    }
}

/// The owner's files are not the reason here, so he is not told to delete any.
fn kept_text(kept: Kept, wanted: u64, free: u64) -> String {
    let way = if kept.in_last {
        "\"Undo last update\" gives it back, but deletes the changes that the last freeze locked \
         in. To keep those changes,"
    } else {
        "Rewind cannot give it back yet. Until then,"
    };
    format!(
        "{} GB of free space is needed on the real disk, and there are {} GB. Your files are not \
         the reason: since a power cut, Rewind itself takes {} GB too much. {way} {} GB more must \
         become free in another way.",
        wanted.div_ceil(GB),
        free / GB,
        kept.bytes / GB,
        wanted.saturating_sub(free).div_ceil(GB).max(1)
    )
}

/// The only place that knows how disks grow. `changed` is how much the running Windows wrote to
/// its disk. The rest of that disk comes back at a normal shutdown, and is as big as what the
/// next one takes. In the original Windows no disk has grown yet. `page_file` is how much more the
/// page file can take. It gets small again at a start, but only after the disk has grown.
pub fn need(original: bool, changed: u64, size_gb: u32, page_file: u64) -> Need {
    let full = u64::from(size_gb) * GB;
    if original {
        Need {
            restart: full + page_file,
            power_cut: 2 * full + page_file,
            kept: None,
        }
    } else {
        Need {
            restart: changed + page_file,
            power_cut: full.max(changed) + page_file,
            kept: None,
        }
    }
}

/// The copied Windows, and what its starts need. Less is needed during setup: the image and the
/// copy, and the copy is never bigger than a full disk.
fn setup_space(data: u64, size_gb: u32, page_file: u64) -> u64 {
    data + need(true, 0, size_gb, page_file).power_cut + SETUP_ROOM
}

/// The smallest disk with room for a big Windows update.
fn sensible_size(data: u64) -> u32 {
    let size = (data + UPDATE_ROOM)
        .max(data.div_ceil(85) * 100)
        .div_ceil(GB);
    u32::try_from(size).unwrap_or(u32::MAX).max(SMALLEST_DISK)
}

pub const SMALLEST_DISK: u32 = 30;
/// An estimate. No update was measured.
const UPDATE_ROOM: u64 = 20 * GB;
/// More than `EARLY_ROOM`, or the owner would be warned right after setup.
const SETUP_ROOM: u64 = 15 * GB;
/// For what this rule cannot see.
const LEAST_ROOM: u64 = 3 * GB;
/// Below this, the owner is warned, and no new layer is started, because it grows too.
const EARLY_ROOM: u64 = 10 * GB;

#[derive(Debug, PartialEq)]
pub enum Space {
    Enough,
    /// A restart fits, but a power cut may not.
    Low(String),
    /// Windows may not start again.
    Full(String),
}

/// The owner gets the difference, or he would have to work it out.
pub fn make_room(wanted: u64, free: u64) -> String {
    format!(
        "{} GB of free space is needed on the real disk, and there are {} GB. Delete or move at \
         least {} GB of files from it, such as games in a folder that is never wiped.",
        wanted.div_ceil(GB),
        free / GB,
        wanted.saturating_sub(free).div_ceil(GB).max(1)
    )
}

/// Whether Windows can start from a session or layer that grows to its full size at once.
pub fn full_size_fits(free: u64, already: u64, size_gb: u32) -> bool {
    free >= full_size_room(already, size_gb)
}

pub fn full_size_room(already: u64, size_gb: u32) -> u64 {
    (u64::from(size_gb) * GB).saturating_sub(already) + LEAST_ROOM
}

/// After a failed freeze: the bytes that must be free to go back to the layer, if they are not. A
/// stopped layer holds only what is in it, and without room to grow again Windows would restart
/// again and again.
pub fn missing_way_back(free: u64, holds: u64, size_gb: u32) -> Option<u64> {
    (!full_size_fits(free, holds, size_gb)).then(|| full_size_room(holds, size_gb))
}

pub fn no_way_back(wanted: u64, free: u64) -> String {
    format!(
        "The changes could not be locked in, and there is no room to go back to them. {} Then \
         restart this PC.",
        make_room(wanted, free)
    )
}

/// The same for `status`, for as long as this start lasts. `rewind-ui.exe` looks for the first words.
pub fn stays_until_room(wanted: u64, free: u64) -> String {
    if free < wanted {
        format!(
            "The next restart may not be clean. {}",
            no_way_back(wanted, free)
        )
    } else {
        "There is enough room now. Restart this PC to finish locking in the changes.".into()
    }
}

/// What the next start from the original Windows needs, if it comes at once.
pub fn restart_room(size_gb: u32, sessions_grow: bool) -> u64 {
    if sessions_grow {
        crate::watch::ENOUGH
    } else {
        need(true, 0, size_gb, 0).restart + LEAST_ROOM
    }
}

pub fn space(free: u64, need: Need) -> Space {
    let wanted = need.power_cut + EARLY_ROOM;
    let numbers = match need.kept {
        Some(kept) => kept_text(kept, wanted, free),
        None => make_room(wanted, free),
    };
    if free < need.restart + LEAST_ROOM {
        Space::Full(format!(
            "The disk is too full. After a restart Windows may not start. Make room before you restart this PC. {numbers}"
        ))
    } else if free < wanted {
        Space::Low(format!(
            "The disk is getting full. After a power cut Windows may not start. {numbers}"
        ))
    } else {
        Space::Enough
    }
}

/// What `status` says while the service still prepares the next start. The window hides a problem
/// that begins like this for the first minutes.
const NOT_READY: &str = "The next clean start is not ready yet";

pub fn add_space(status: &mut Status, space: Space) {
    match space {
        Space::Enough => {}
        Space::Low(text) => warn(status, text),
        // Somebody at the original Windows wants to be there. `Problem` would say otherwise.
        Space::Full(text) if status.protection == Protection::Original => warn(status, text),
        Space::Full(text) => {
            status.protection = Protection::Problem;
            status.problem = Some(match status.problem.take() {
                // The full disk can be the reason, and the owner must act at once.
                Some(other) if other.starts_with(NOT_READY) => format!("{text} {other}"),
                Some(other) => format!("{other} {text}"),
                None => text,
            });
        }
    }
}

/// Before other warnings, such as why a freeze failed. The tray shows only the first sentence.
pub fn warn(status: &mut Status, text: String) {
    status.warning = Some(match status.warning.take() {
        Some(other) => format!("{text} {other}"),
        None => text,
    });
}

pub fn check_thaw_space(free: u64, need: Need) -> Result<()> {
    match space(free, need) {
        Space::Enough => Ok(()),
        Space::Low(text) | Space::Full(text) => bail!("{text} Nothing was changed."),
    }
}

/// The copied files must leave Windows some room to work in.
pub fn image_fits(image: u64, size_gb: u32) -> bool {
    image <= u64::from(size_gb) * GB / 100 * 85
}

/// What is there when an administrator uninstalls Rewind from the original Windows.
#[derive(Clone, Copy, Debug)]
pub struct Traces {
    pub password: bool,
    /// Also true for a damaged one.
    pub state: bool,
    pub setup_done: bool,
    pub boot_entries: bool,
    /// Virtual disks of frozen drives or folders, which can hold the only copy of files.
    pub moved_files: bool,
}

impl Traces {
    /// Only a setup that never reached its end can be removed without the owner password. A PC that
    /// was finished and lost its state is not one: any other trace of the end is enough.
    pub fn need_password(self) -> bool {
        let was_finished = self.setup_done || self.boot_entries || self.moved_files;
        self.state || (self.password && was_finished)
    }
}

/// Whether the original Windows runs although nobody asked for it: it stopped after it was
/// wanted, and the start after that should have been Rewind. `last_stop` is when this original
/// Windows was last shut down. A warning too many is better than an unprotected PC that looks fine.
pub fn fell_back(asked: u64, last_stop: Option<u64>) -> bool {
    last_stop.is_none_or(|stop| stop > asked)
}

/// What must start next, once the boot rules or a command have finished. `None` when only the boot
/// rules know what to do.
pub fn next_start(state: &State, booted: Booted) -> Option<BootTarget> {
    let fresh = BootTarget::Session(state.fresh);
    match (state.mode, booted) {
        (Mode::Maintenance(n), Booted::Session(_)) => Some(BootTarget::Layer(n)),
        (Mode::Maintenance(n), Booted::Layer(id)) if id == n => Some(BootTarget::Layer(n)),
        (Mode::Commit(n), Booted::Layer(id)) if id == n => Some(fresh),
        (Mode::Frozen(n), Booted::Session(s)) if s != state.fresh && state.session_layer == n => {
            Some(fresh)
        }
        _ => None,
    }
}

/// A program could ask for the menu again and again, and every time the PC restarts.
const MENU_AFTER: Duration = Duration::from_secs(60);

/// Refuses a restart into the boot menu when the menu would not be safe. Nobody gives a password
/// for it. Returns what the menu starts by itself.
/// `rewind-ui.exe` looks for the first words of some of these texts.
pub fn check_menu(
    state: &State,
    booted: Booted,
    config: &Config,
    uptime: Duration,
) -> Result<BootTarget> {
    if booted == Booted::Original {
        bail!("This is the original Windows already.");
    }
    if config.menu.is_none() {
        bail!("This PC has no boot menu with the original Windows. Use \"rewind original\".");
    }
    let is_closed = |accounts: &Accounts| accounts.changed.iter().all(|c| c.at.is_some());
    if !config.accounts.as_ref().is_some_and(is_closed) {
        bail!(
            "Setup did not finish closing the original Windows for customers, so the menu is not shown."
        );
    }
    if let Some(open) = &config.original_open {
        bail!("Everybody could use the original Windows, so the menu is not shown. {open}");
    }
    if matches!(state.mode, Mode::Commit(_)) {
        bail!("This PC is saving changes. Wait until it is frozen, then try again.");
    }
    // A dropped layer can still have its full size. After a power cut, the session that the menu
    // starts would be a third disk of that size, and there is room for two.
    if matches!(state.mode, Mode::Frozen(n) if state.layers.len() != state.chain(n).len()) {
        bail!("This PC is not finished with the last change. Restart it, then try again.");
    }
    let next = next_start(state, booted)
        .context("The next start is not ready yet. Try again in a minute.")?;
    if uptime < MENU_AFTER {
        let wait = (MENU_AFTER - uptime).as_secs() + 1;
        bail!("Windows has just started. Try again in {wait} seconds.");
    }
    Ok(next)
}

/// Closing a virtual disk may take 10 minutes before it counts as hanging, and the service tries the
/// boot rules again for about a minute.
const FINISHING_LIMIT: Duration = Duration::from_secs(15 * 60);

pub const FINISHING_TOO_LONG: &str = "This PC should have restarted by itself by now. Restart the PC. \
    Rewind then goes on where it stopped.";

/// Whether to stop telling the owner to wait. Counts from the start of Windows or from the last
/// saved state, whichever is later. `state_age` is `None` if the clock was changed. A thawed
/// Windows can have been running for hours before the freeze, so its start alone says nothing.
pub fn finishing_too_long(booted: Booted, uptime: Duration, state_age: Option<Duration>) -> bool {
    let waited = match (state_age, booted) {
        (Some(age), _) => age.min(uptime),
        (None, Booted::Session(_)) => uptime,
        (None, _) => return false,
    };
    waited > FINISHING_LIMIT
}

fn is_home(edition: &str) -> bool {
    edition.starts_with("Core")
}

/// Windows 11 still calls itself "Windows 10" in the registry, so only the build number is reliable.
pub fn is_windows_11(build: u32) -> bool {
    build >= 22000
}

pub fn windows_name(build: u32, edition: &str, version: &str) -> String {
    let major = if is_windows_11(build) { 11 } else { 10 };
    let edition = match edition {
        "Professional" => "Pro",
        e if is_home(e) => "Home",
        e => e,
    };
    format!("Windows {major} {edition} {version} (build {build})").replace("  ", " ")
}

/// Turns `C:\Games\` or `\Games` into `Games`, and refuses folders that Windows itself needs.
pub fn outside_folder(input: &str, system_drive: &str) -> Result<String> {
    let mut path = input.trim().replace('/', "\\");
    if path.as_bytes().get(1) == Some(&b':') {
        if !path[..2].eq_ignore_ascii_case(system_drive) {
            bail!("{input} is not on {system_drive}, so it already stays outside. Leave it out.");
        }
        path.drain(..2);
    }
    let folder = path.trim_matches('\\').to_string();
    let allowed = |c: char| c.is_ascii_alphanumeric() || r" -_.()+'\".contains(c);
    if folder.is_empty()
        || !folder.chars().all(allowed)
        || folder
            .split('\\')
            .any(|p| p.is_empty() || p.starts_with('.') || p.ends_with('.'))
    {
        bail!("Not a usable folder name: {input}");
    }
    const NEEDED: [&str; 9] = [
        "Windows",
        "Users",
        "Program Files",
        "Program Files (x86)",
        "ProgramData",
        "Rewind",
        "Recovery",
        "Boot",
        "System Volume Information",
    ];
    let first = folder.split('\\').next().unwrap_or_default();
    let whole = !folder.contains('\\');
    let always = ["Windows", "Rewind"]
        .iter()
        .any(|n| n.eq_ignore_ascii_case(first));
    if always || (whole && NEEDED.iter().any(|n| n.eq_ignore_ascii_case(&folder))) {
        bail!("{folder} is part of Windows and cannot stay outside.");
    }
    Ok(folder)
}

/// Not copied into the new disk.
pub const NOT_COPIED: [&str; 9] = [
    r"\$ntfs.log",
    r"\hiberfil.sys",
    r"\pagefile.sys",
    r"\swapfile.sys",
    r"\System Volume Information",
    r"\$Recycle.Bin",
    r"\Windows\CSC",
    r"\Rewind",
    r"\RewindTest",
];

/// DISM's exclusion file.
pub fn capture_exclusions(outside: &[String]) -> String {
    let mut out = String::from("[ExclusionList]\r\n");
    for path in NOT_COPIED
        .iter()
        .map(|p| p.to_string())
        .chain(outside.iter().map(|f| format!(r"\{f}")))
    {
        out += &if path.contains(' ') {
            format!("\"{path}\"\r\n")
        } else {
            format!("{path}\r\n")
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Changed;
    use crate::bcd::Menu;
    use rewind_core::engine;
    use rewind_core::status::Service;
    use rewind_core::types::{Layer, Session};

    fn good() -> Facts {
        Facts {
            build: 19045,
            edition: "Professional".into(),
            architecture: "AMD64".into(),
            uefi: true,
            file_system: "NTFS".into(),
            encryption: Some(0),
            free: 200 * GB,
            data: 40 * GB,
            size_gb: 64,
            page_file: 0,
        }
    }

    #[test]
    fn setup_waits_for_a_test_on_windows_11() {
        let blockers_of = |build| blockers(&Facts { build, ..good() });
        for build in [19041, 19045] {
            assert!(blockers_of(build).is_empty(), "{build}");
        }
        for build in [22000, 22631, 26100, 26200] {
            assert_eq!(blockers_of(build), [NOT_ON_WINDOWS_11], "{build}");
        }
    }

    #[test]
    fn knows_what_must_start_next() {
        let mut state = State::installed();
        state.layers.push(Layer {
            id: 1,
            parent: Some(0),
        });
        let (a, b) = (Booted::Session(Session::A), Booted::Session(Session::B));
        let next = |state: &State, booted| next_start(state, booted);
        // Session A was made for this start, and the rules have not run yet.
        assert_eq!(next(&state, a), None);
        state.fresh = Session::B;
        let fresh = Some(BootTarget::Session(Session::B));
        assert_eq!(next(&state, a), fresh);
        assert_eq!(next(&state, b), None);
        assert_eq!(next(&state, Booted::Layer(1)), None);
        assert_eq!(next(&state, Booted::Original), None);
        state.mode = Mode::Maintenance(1);
        for booted in [a, Booted::Layer(1)] {
            assert_eq!(next(&state, booted), Some(BootTarget::Layer(1)));
        }
        assert_eq!(next(&state, Booted::Layer(0)), None);
        state.mode = Mode::Commit(1);
        assert_eq!(next(&state, Booted::Layer(1)), fresh);
        assert_eq!(next(&state, b), None);
        // The sessions are not made from layer 1 yet.
        state.mode = Mode::Frozen(1);
        assert_eq!(next(&state, a), None);
    }

    #[test]
    fn the_menu_comes_only_when_it_is_safe() {
        let mut state = State::installed();
        state.fresh = Session::B;
        let a = Booted::Session(Session::A);
        let changed = |at| {
            let name = "Shop".into();
            let changed = vec![Changed { name, at }];
            Some(Accounts {
                changed,
                ..Default::default()
            })
        };
        let config = Config {
            menu: Some(Menu::default()),
            accounts: changed(Some(5)),
            ..Config::default()
        };
        let late = Duration::from_secs(60);
        let next = check_menu(&state, a, &config, late).unwrap();
        assert_eq!(next, BootTarget::Session(Session::B));

        let refused = |state: &State, booted, config: &Config, uptime| {
            let error = check_menu(state, booted, config, uptime).unwrap_err();
            error.to_string()
        };
        let text = refused(&state, a, &config, Duration::from_secs(20));
        assert!(text.ends_with("in 41 seconds."), "{text}");
        assert!(refused(&state, Booted::Original, &config, late).contains("already"));
        // The boot rules have not run in session B.
        let b = Booted::Session(Session::B);
        assert!(refused(&state, b, &config, late).contains("not ready"));

        let no_menu = Config {
            menu: None,
            ..config.clone()
        };
        assert!(refused(&state, a, &no_menu, late).contains("no boot menu"));
        for accounts in [None, changed(None)] {
            let unfinished = Config {
                accounts,
                ..config.clone()
            };
            assert!(refused(&state, a, &unfinished, late).contains("did not finish"));
        }
        let open = Config {
            original_open: Some("These accounts have no password: Shop.".into()),
            ..config.clone()
        };
        assert!(refused(&state, a, &open, late).ends_with("no password: Shop."));

        state.layers.push(Layer {
            id: 1,
            parent: Some(0),
        });
        let text = refused(&state, a, &config, late);
        assert!(text.contains("not finished"), "layer 1 was dropped: {text}");
        state.mode = Mode::Maintenance(1);
        let next = check_menu(&state, Booted::Layer(1), &config, late).unwrap();
        assert_eq!(next, BootTarget::Layer(1));
        state.mode = Mode::Commit(1);
        assert!(refused(&state, Booted::Layer(1), &config, late).contains("saving"));
    }

    #[test]
    fn notices_an_original_windows_that_nobody_asked_for() {
        // During setup, and right after "rewind original".
        assert!(!fell_back(100, Some(50)));
        // It was shut down after that, so Rewind should be running now.
        assert!(fell_back(100, Some(200)));
        assert!(fell_back(100, None));
    }

    #[test]
    fn finishing_does_not_last_for_ever() {
        let session = Booted::Session(rewind_core::types::Session::A);
        let layer = Booted::Layer(1);
        let minutes = |n: u64| Duration::from_secs(n * 60);
        // The state was saved before the restart, and the slowest close is still running.
        assert!(!finishing_too_long(session, minutes(12), Some(minutes(14))));
        assert!(finishing_too_long(session, minutes(16), Some(minutes(18))));
        // "Freeze PC" after hours of updates.
        assert!(!finishing_too_long(layer, minutes(300), Some(minutes(1))));
        assert!(finishing_too_long(layer, minutes(300), Some(minutes(16))));
        // The clock was changed.
        assert!(!finishing_too_long(session, minutes(12), None));
        assert!(finishing_too_long(session, minutes(16), None));
        assert!(!finishing_too_long(layer, minutes(300), None));
    }

    #[test]
    fn a_good_pc_passes() {
        assert!(blockers(&good()).is_empty());
        assert!(
            blockers(&Facts {
                build: 19041,
                encryption: None,
                free: 183 * GB,
                ..good()
            })
            .is_empty()
        );
    }

    #[test]
    fn each_problem_is_reported_once() {
        let bad = [
            Facts {
                build: 19040,
                ..good()
            },
            Facts {
                architecture: "ARM64".into(),
                ..good()
            },
            Facts {
                edition: "CoreSingleLanguage".into(),
                ..good()
            },
            Facts {
                uefi: false,
                ..good()
            },
            Facts {
                file_system: "ReFS".into(),
                ..good()
            },
            Facts {
                encryption: Some(1),
                ..good()
            },
            Facts {
                free: 183 * GB - 1,
                ..good()
            },
            Facts {
                data: 65 * GB,
                free: 500 * GB,
                ..good()
            },
        ];
        for facts in bad {
            assert_eq!(blockers(&facts).len(), 1, "{facts:?}");
        }
    }

    /// Examples. How much a PC has to copy is only known on that PC.
    #[test]
    fn a_refused_pc_is_told_what_it_needs() {
        let pc = |free, data, size_gb| {
            blockers(&Facts {
                free: free * GB,
                data: data * GB,
                size_gb,
                ..good()
            })
        };
        assert_eq!(
            pc(150, 25, 64),
            [
                "168 GB of free space is needed for a 64 GB disk, because a power cut can leave two of them. There are 150 GB. \
                 A smaller disk fits: --size-gb 45. It leaves 20 GB for Windows updates and new programs."
            ]
        );
        assert!(pc(150, 25, 45).is_empty());
        assert_eq!(
            pc(117, 25, 64),
            [
                "168 GB of free space is needed for a 64 GB disk, because a power cut can leave two of them. There are 117 GB. \
                 Even a 45 GB disk, the smallest that leaves room for Windows updates, needs 130 GB. Free some space, or keep game folders outside."
            ]
        );
        // Never a bigger disk than the owner asked for.
        assert!(pc(100, 25, 40)[0].ends_with("There are 100 GB."));
    }

    #[test]
    fn the_offered_size_is_sensible() {
        assert_eq!(sensible_size(5 * GB), SMALLEST_DISK);
        assert_eq!(sensible_size(45 * GB), 65);
        for data in 0..1500 {
            assert!(image_fits(data * GB, sensible_size(data * GB)), "{data}");
        }
    }

    #[test]
    fn setup_itself_never_needs_more_than_what_it_checks() {
        for size in SMALLEST_DISK..=2000 {
            // As much as `image_fits` allows. The image is compressed, so this is the worst.
            let data = u64::from(size) * GB / 100 * 85;
            let image_and_copy = 2 * data;
            assert!(image_and_copy < setup_space(data, size, 0));
        }
    }

    /// 256 GB disk, 8 GB of memory, and a page file that has 2 of its 16 GB.
    #[test]
    fn the_page_file_can_still_grow() {
        let page_file = 14 * GB;
        let pc = |free| Facts {
            free: free * GB,
            data: 40 * GB,
            size_gb: 64,
            page_file,
            ..good()
        };
        assert!(blockers(&pc(197)).is_empty());
        assert_eq!(blockers(&pc(196)).len(), 1);
        // Once it has grown, the same free space is enough again.
        let session = |page_file| need(false, GB, 64, page_file);
        assert_eq!(space(88 * GB, session(page_file)), Space::Enough);
        assert_eq!(space(74 * GB, session(0)), Space::Enough);
        assert!(matches!(space(87 * GB, session(page_file)), Space::Low(_)));
        assert!(matches!(space(17 * GB, session(page_file)), Space::Full(_)));
    }

    /// Free space in GB, as measured with a 40 GB disk: 166.7 in the original Windows, 126.7 while
    /// session A runs, and 86.7 after a power cut, until A is replaced.
    #[test]
    fn a_power_cut_fits_wherever_setup_allowed_the_disk() {
        let (original, session) = (need(true, 0, 40, 0), need(false, GB, 40, 0));
        assert_eq!(space(166 * GB, original), Space::Enough);
        assert_eq!(space(126 * GB, session), Space::Enough);

        let after_setup = setup_space(45 * GB, 40, 0) - 45 * GB;
        assert_eq!(space(after_setup, original), Space::Enough);
        assert_eq!(space(after_setup - 40 * GB, session), Space::Enough);
        // Two full disks, and Windows still has room.
        assert!(after_setup - 80 * GB > LEAST_ROOM);
    }

    #[test]
    fn a_warning_for_a_power_cut_and_a_problem_for_a_restart() {
        let session = need(false, GB, 40, 0);
        assert_eq!(space(50 * GB, session), Space::Enough);
        assert!(matches!(space(50 * GB - 1, session), Space::Low(_)));
        assert!(matches!(space(4 * GB, session), Space::Low(_)));
        assert!(matches!(space(4 * GB - 1, session), Space::Full(_)));

        let original = need(true, 0, 40, 0);
        assert_eq!(space(90 * GB, original), Space::Enough);
        assert!(matches!(space(90 * GB - 1, original), Space::Low(_)));
        assert!(matches!(space(43 * GB - 1, original), Space::Full(_)));
    }

    #[test]
    fn the_owner_reads_both_numbers() {
        for (free, start) in [
            (12, "The disk is getting full. "),
            (2, "The disk is too full. "),
        ] {
            let (Space::Low(text) | Space::Full(text)) = space(free * GB, need(false, GB, 40, 0))
            else {
                panic!("not enough")
            };
            // The app looks for the start.
            assert!(text.starts_with(start), "{text}");
            assert!(text.contains("50 GB of free space is needed"), "{text}");
            assert!(text.contains(&format!("there are {free} GB")), "{text}");
        }
    }

    #[test]
    fn a_full_disk_is_not_hidden_while_the_next_start_is_prepared() {
        let session = Session::A;
        let mut state = State::installed();
        state.fresh = session.other();
        let not_ready = engine::status(Some(&state), Booted::Session(session), Service::Working);
        let first = |status: &Status| status.problem.clone().unwrap_or_default();
        // From core, where these words must stay.
        assert!(first(&not_ready).starts_with(NOT_READY));
        let need = need(false, GB, 40, 0);

        let mut full = not_ready.clone();
        add_space(&mut full, space(2 * GB, need));
        assert_eq!(full.protection, Protection::Problem);
        assert!(first(&full).starts_with("The disk is too full."));
        assert!(first(&full).contains(NOT_READY));

        let mut low = not_ready.clone();
        add_space(&mut low, space(12 * GB, need));
        assert_eq!(low.problem, not_ready.problem);
        let warning = low.warning.unwrap();
        assert!(warning.starts_with("The disk is getting full."));

        // The window knows other problems by their first words.
        let mut other = not_ready.clone();
        other.problem = Some("Something else.".into());
        add_space(&mut other, space(2 * GB, need));
        assert!(first(&other).starts_with("Something else. The disk is too full."));
    }

    #[test]
    fn thaw_space() {
        let need = need(false, GB, 40, 0);
        assert!(check_thaw_space(50 * GB, need).is_ok());
        let error = check_thaw_space(49 * GB, need).unwrap_err().to_string();
        assert!(error.ends_with("Nothing was changed."), "{error}");
    }

    /// As in the VM: two cuts left two layers of 40 GB, and 28 GB were free.
    #[test]
    fn nobody_deletes_games_for_what_rewind_holds() {
        let ask = |kept, free: u64| {
            let need = Need {
                kept,
                ..need(false, 17 * GB, 40, 17 * GB)
            };
            let error = check_thaw_space(free * GB, need).unwrap_err().to_string();
            let (Space::Low(warning) | Space::Full(warning)) = space(free * GB, need) else {
                panic!("not enough")
            };
            assert_eq!(error, format!("{warning} Nothing was changed."));
            error
        };
        let small = 200 << 20;
        let one = Kept::new(&[39 * GB, small, 0], true);
        let text = ask(one, 28);
        assert!(
            !text.contains("games") && !text.contains("Delete"),
            "{text}"
        );
        assert!(text.contains("takes 39 GB too much"), "{text}");
        assert!(
            text.contains("deletes the changes that the last freeze locked in"),
            "{text}"
        );
        assert!(text.contains(" 39 GB more must become free"), "{text}");
        assert!(ask(one, 2).starts_with("The disk is too full."));

        // Not where it would not help: older layers, while thawed, and the first layer.
        for kept in [
            Kept::new(&[39 * GB, 39 * GB, 0], true),
            Kept::new(&[small, 39 * GB, 0], true),
            Kept::new(&[39 * GB, 0], false),
            Kept::new(&[39 * GB], true),
        ] {
            let text = ask(kept, 28);
            assert!(!text.contains("Undo") && !text.contains("games"), "{text}");
        }
        assert_eq!(Kept::new(&[small, small, 0], true), None);
        assert!(ask(None, 28).contains("games"));
    }

    #[test]
    fn only_an_unfinished_setup_goes_without_the_password() {
        let unfinished = Traces {
            password: true,
            state: false,
            setup_done: false,
            boot_entries: false,
            moved_files: false,
        };
        assert!(!unfinished.need_password());
        let state = Traces {
            state: true,
            ..unfinished
        };
        let moved_files = Traces {
            moved_files: true,
            ..unfinished
        };
        assert!(state.need_password() && moved_files.need_password());

        // An uninstall that was cut off after it deleted the password. It was asked for before.
        let half_removed = Traces {
            password: false,
            setup_done: true,
            ..unfinished
        };
        assert!(!half_removed.need_password());
    }

    #[test]
    fn a_finished_pc_that_lost_its_state_is_not_unfinished() {
        let finished = Traces {
            password: true,
            state: true,
            setup_done: true,
            boot_entries: true,
            moved_files: false,
        };
        // A damaged state file is still there.
        assert!(finished.need_password());
        for (setup_done, boot_entries) in [(true, true), (true, false), (false, true)] {
            let lost = Traces {
                state: false,
                setup_done,
                boot_entries,
                ..finished
            };
            assert!(lost.need_password(), "{lost:?}");
        }
    }

    #[test]
    fn image_size() {
        assert!(image_fits(54 * GB, 64));
        assert!(!image_fits(55 * GB, 64));
    }

    #[test]
    fn names_of_windows() {
        assert_eq!(
            windows_name(22631, "Professional", "23H2"),
            "Windows 11 Pro 23H2 (build 22631)"
        );
        assert_eq!(
            windows_name(19045, "Enterprise", ""),
            "Windows 10 Enterprise (build 19045)"
        );
    }

    #[test]
    fn outside_folders() {
        let ok = |s| outside_folder(s, "C:").unwrap();
        assert_eq!(ok("Games"), "Games");
        assert_eq!(ok(r"c:\Riot Games\"), "Riot Games");
        assert_eq!(
            ok(r"\Program Files (x86)\Steam"),
            r"Program Files (x86)\Steam"
        );
        for bad in [
            "",
            r"C:\",
            "windows",
            r"Windows\Temp",
            "Users",
            "Program Files",
            "Rewind",
            r"..\x",
            r"a\..\b",
            "a&b",
            "a%b",
            "a*",
            r"D:\Games",
            "Lar\u{f3}",
        ] {
            assert!(outside_folder(bad, "C:").is_err(), "{bad}");
        }
    }

    #[test]
    fn the_owner_reads_how_much_to_delete() {
        let text = make_room(63 * GB, 40 * GB + 1);
        assert!(text.starts_with("63 GB of free space is needed"), "{text}");
        assert!(
            text.contains("there are 40 GB. Delete or move at least 23 GB"),
            "{text}"
        );
        assert!(make_room(GB, GB).contains("at least 1 GB"));
        // A layer that holds 10 GB already grows by the rest.
        assert!(full_size_fits(53 * GB, 10 * GB, 60));
        assert!(!full_size_fits(53 * GB, 9 * GB, 60));
        assert_eq!(restart_room(60, false), 63 * GB);
        assert!(restart_room(60, true) < 20 * GB);
    }

    /// On a 40 GB disk a layer ran at its full size, stopped, and now holds 4 GB. Games were added
    /// on the real disk meanwhile, and the small sessions could not be made.
    #[test]
    fn a_failed_freeze_does_not_start_a_layer_without_room() {
        let (holds, size, free) = (4 * GB, 40, 25 * GB);
        assert!(!full_size_fits(free, 0, size), "a full-size session fits");
        let wanted = missing_way_back(free, holds, size).expect("the layer would be started");
        assert_eq!(wanted, 39 * GB);
        let text = stays_until_room(wanted, free);
        assert!(text.starts_with("The next restart may not be clean. The changes could not"));
        assert!(text.contains("at least 14 GB"), "{text}");
        // What the owner deletes is enough, and `status` then says so.
        let free = free + 14 * GB;
        assert_eq!(missing_way_back(free, holds, size), None);
        assert!(stays_until_room(wanted, free).starts_with("There is enough room now."));
    }

    #[test]
    fn exclusions_are_quoted_when_needed() {
        let text = capture_exclusions(&["Games".into(), "Riot Games".into()]);
        assert!(text.starts_with("[ExclusionList]\r\n"));
        for line in [r"\Rewind", r"\Games", r#""\Riot Games""#, r"\pagefile.sys"] {
            assert!(text.lines().any(|l| l == line), "{line}");
        }
    }
}
