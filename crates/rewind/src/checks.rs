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
    let need = setup_space(f.size_gb);
    if f.free < need {
        out.push(format!(
            "{} GB of free space is needed. There are {} GB.",
            need / GB,
            f.free / GB
        ));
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

/// Windows stops with bug check 0x136 when a disk it starts from cannot grow to its full size.
/// So there must be room for the full base disk, one full child, and the page file.
fn setup_space(size_gb: u32) -> u64 {
    (2 * u64::from(size_gb) + 20) * GB
}

/// A new layer needs the same room. The running session's space comes back when it is reset.
pub fn check_thaw_space(free: u64, running_session: u64, size_gb: u32) -> Result<()> {
    let need = (u64::from(size_gb) + 2) * GB;
    let have = free + running_session;
    if have < need {
        bail!(
            "Not enough free space to start with a new layer: {} GB needed, {} GB available. Nothing was changed.",
            need / GB,
            have / GB
        );
    }
    Ok(())
}

/// The copied files must leave Windows some room to work in.
pub fn image_fits(image: u64, size_gb: u32) -> bool {
    image <= u64::from(size_gb) * GB / 100 * 85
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
    fn a_good_pc_passes() {
        assert!(blockers(&good()).is_empty());
        assert!(
            blockers(&Facts {
                build: 19041,
                encryption: None,
                free: 148 * GB,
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
                free: 148 * GB - 1,
                ..good()
            },
            Facts {
                data: 65 * GB,
                ..good()
            },
        ];
        for facts in bad {
            assert_eq!(blockers(&facts).len(), 1, "{facts:?}");
        }
    }

    #[test]
    fn thaw_space() {
        assert!(check_thaw_space(66 * GB, 0, 64).is_ok());
        assert!(check_thaw_space(20 * GB, 50 * GB, 64).is_ok());
        assert!(check_thaw_space(65 * GB, 0, 64).is_err());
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
