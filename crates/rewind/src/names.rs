//! Where things are inside the Rewind folder, and which file a boot path means.

use rewind_core::store::Paths;
use rewind_core::types::{Booted, Session};

pub const FOLDER: &str = "Rewind";
pub const CONFIG: &str = "config.json";
pub const SERVICE: &str = "Rewind";
/// Programs that setup copies next to each other, when they are present.
pub const PROGRAMS: [&str; 2] = ["rewind.exe", "rewind-ui.exe"];

/// Which disk of Rewind a boot path names. `None` for a disk that is not Rewind's.
pub fn booted_from(path: &str) -> Option<Booted> {
    let path = path.trim();
    let name = path.to_ascii_lowercase();
    let name = name.strip_suffix(".vhdx")?;
    let number = &name[name.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
    let known = [
        Some(Booted::Session(Session::A)),
        Some(Booted::Session(Session::B)),
        number.parse().ok().map(Booted::Layer),
    ];
    let is_it = |b: &Booted| vhd_path(*b).is_some_and(|p| p.eq_ignore_ascii_case(path));
    known.into_iter().flatten().find(is_it)
}

/// The path of a disk as boot entries name it, without the drive. `None` for the original Windows.
pub fn vhd_path(booted: Booted) -> Option<String> {
    let paths = Paths::new(format!(r"\{FOLDER}"));
    let file = match booted {
        Booted::Session(session) => paths.session(session),
        Booted::Layer(id) => paths.layer(id),
        Booted::Original => return None,
    };
    Some(file.to_string_lossy().replace('/', r"\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_disks() {
        for (path, booted) in [
            (r"\Rewind\disks\session-a.vhdx", Booted::Session(Session::A)),
            (r"\REWIND\Disks\SESSION-B.VHDX", Booted::Session(Session::B)),
            (r"\Rewind\disks\layer-0.vhdx", Booted::Layer(0)),
            (r"\Rewind\disks\layer-12.vhdx", Booted::Layer(12)),
        ] {
            assert_eq!(booted_from(path), Some(booted));
            assert!(vhd_path(booted).unwrap().eq_ignore_ascii_case(path));
        }
        assert_eq!(vhd_path(Booted::Original), None);
    }

    #[test]
    fn other_disks() {
        for path in [
            r"\RewindTest\disks\session-a.vhdx",
            r"\Rewind\sessions\a.vhdx",
            r"\Rewind\disks\session-c.vhdx",
            r"\Rewind\disks\layer-x.vhdx",
            r"\Rewind\disks\layer-01.vhdx",
            r"\Rewind\disks\template-0.vhdx",
            r"\Rewind\disks\new-layer-0.vhdx",
            r"\other.vhdx",
            ".vhdx",
            "",
        ] {
            assert_eq!(booted_from(path), None, "{path}");
        }
    }
}
