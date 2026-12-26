//! Decisions about whether this PC can be set up. No Windows calls.

use anyhow::{Result, bail};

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
}

/// Reasons setup must not start.
pub fn blockers(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    if f.build < 19041 {
        out.push(format!(
            "Windows 10 version 2004 or later, or Windows 11, is needed. This is build {}.",
            f.build
        ));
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
    if f.free < setup_space(f.data, f.size_gb) {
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
    let need = |size| setup_space(f.data, size).div_ceil(GB);
    let mut text = format!(
        "{} GB of free space is needed for a {} GB disk, because a power cut can leave two of them. There are {} GB.",
        need(f.size_gb),
        f.size_gb,
        f.free / GB
    );
    let size = sensible_size(f.data);
    if size < f.size_gb {
        let left = u64::from(size).saturating_sub(f.data.div_ceil(GB));
        text += &if f.free >= setup_space(f.data, size) {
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
}

/// The only place that knows how disks grow. `changed` is how much the running Windows wrote to
/// its disk. The rest of that disk comes back at a normal shutdown, and is as big as what the
/// next one takes. In the original Windows no disk has grown yet.
pub fn need(original: bool, changed: u64, size_gb: u32) -> Need {
    let full = u64::from(size_gb) * GB;
    if original {
        Need {
            restart: full,
            power_cut: 2 * full,
        }
    } else {
        Need {
            restart: changed,
            power_cut: full.max(changed),
        }
    }
}

/// The copied Windows, and what its starts need. Less is needed during setup: the image and the
/// copy, and the copy is never bigger than a full disk.
fn setup_space(data: u64, size_gb: u32) -> u64 {
    data + need(true, 0, size_gb).power_cut + SETUP_ROOM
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
/// For the page file and what this rule cannot see.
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

pub fn space(free: u64, need: Need) -> Space {
    let wanted = need.power_cut + EARLY_ROOM;
    let numbers = format!(
        "{} GB of free space is needed on the real disk, and there are {} GB. \
         Delete or move files from it, such as games in a folder that is never wiped.",
        wanted.div_ceil(GB),
        free / GB
    );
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

/// Whether the original Windows runs although nobody asked for it: it stopped after it was
/// wanted, and the start after that should have been Rewind. `last_stop` is when this original
/// Windows was last shut down. A warning too many is better than an unprotected PC that looks fine.
pub fn fell_back(asked: u64, last_stop: Option<u64>) -> bool {
    last_stop.is_none_or(|stop| stop > asked)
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

/// DISM's exclusion file: what must not be copied into the new disk.
pub fn capture_exclusions(outside: &[String]) -> String {
    const ALWAYS: [&str; 9] = [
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
    let mut out = String::from("[ExclusionList]\r\n");
    for path in ALWAYS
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
        }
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
            assert!(image_and_copy < setup_space(data, size));
        }
    }

    /// Free space in GB, as measured with a 40 GB disk: 166.7 in the original Windows, 126.7 while
    /// session A runs, and 86.7 after a power cut, until A is replaced.
    #[test]
    fn a_power_cut_fits_wherever_setup_allowed_the_disk() {
        let (original, session) = (need(true, 0, 40), need(false, GB, 40));
        assert_eq!(space(166 * GB, original), Space::Enough);
        assert_eq!(space(126 * GB, session), Space::Enough);

        let after_setup = setup_space(45 * GB, 40) - 45 * GB;
        assert_eq!(space(after_setup, original), Space::Enough);
        assert_eq!(space(after_setup - 40 * GB, session), Space::Enough);
        // Two full disks, and Windows still has room.
        assert!(after_setup - 80 * GB > LEAST_ROOM);
    }

    #[test]
    fn a_warning_for_a_power_cut_and_a_problem_for_a_restart() {
        let session = need(false, GB, 40);
        assert_eq!(space(50 * GB, session), Space::Enough);
        assert!(matches!(space(50 * GB - 1, session), Space::Low(_)));
        assert!(matches!(space(4 * GB, session), Space::Low(_)));
        assert!(matches!(space(4 * GB - 1, session), Space::Full(_)));

        let original = need(true, 0, 40);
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
            let (Space::Low(text) | Space::Full(text)) = space(free * GB, need(false, GB, 40))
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
    fn thaw_space() {
        let need = need(false, GB, 40);
        assert!(check_thaw_space(50 * GB, need).is_ok());
        let error = check_thaw_space(49 * GB, need).unwrap_err().to_string();
        assert!(error.ends_with("Nothing was changed."), "{error}");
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
    fn exclusions_are_quoted_when_needed() {
        let text = capture_exclusions(&["Games".into(), "Riot Games".into()]);
        assert!(text.starts_with("[ExclusionList]\r\n"));
        for line in [r"\Rewind", r"\Games", r#""\Riot Games""#, r"\pagefile.sys"] {
            assert!(text.lines().any(|l| l == line), "{line}");
        }
    }
}
