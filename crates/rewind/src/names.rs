//! Where things are inside the Rewind folder, and which file a boot path means.

use rewind_core::types::{Booted, Session};

pub const FOLDER: &str = "Rewind";
pub const CONFIG: &str = "config.json";
pub const SERVICE: &str = "Rewind";
/// Programs that setup copies next to each other, when they are present.
pub const PROGRAMS: [&str; 2] = ["rewind.exe", "rewind-ui.exe"];

/// `\Rewind\sessions\a.vhdx` -> session A. `None` for a disk that is not Rewind's.
pub fn booted_from(vhd_path: &str) -> Option<Booted> {
    let path = vhd_path.trim().to_ascii_lowercase();
    let rest = path.strip_prefix(r"\rewind\")?.strip_suffix(".vhdx")?;
    match rest.split_once('\\')? {
        ("sessions", "a") => Some(Booted::Session(Session::A)),
        ("sessions", "b") => Some(Booted::Session(Session::B)),
        ("layers", id) => id.parse().ok().map(Booted::Layer),
        _ => None,
    }
}

/// The opposite of [`booted_from`]. `None` for the original Windows.
pub fn vhd_path(booted: Booted) -> Option<String> {
    match booted {
        Booted::Session(Session::A) => Some(r"\Rewind\sessions\a.vhdx".into()),
        Booted::Session(Session::B) => Some(r"\Rewind\sessions\b.vhdx".into()),
        Booted::Layer(id) => Some(format!(r"\Rewind\layers\{id}.vhdx")),
        Booted::Original => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_disks() {
        assert_eq!(
            booted_from(r"\Rewind\sessions\a.vhdx"),
            Some(Booted::Session(Session::A))
        );
        assert_eq!(
            booted_from(r"\REWIND\Sessions\B.VHDX"),
            Some(Booted::Session(Session::B))
        );
        assert_eq!(
            booted_from(r"\Rewind\layers\12.vhdx"),
            Some(Booted::Layer(12))
        );
    }

    #[test]
    fn paths_go_both_ways() {
        for booted in [
            Booted::Session(Session::A),
            Booted::Session(Session::B),
            Booted::Layer(12),
        ] {
            assert_eq!(booted_from(&vhd_path(booted).unwrap()), Some(booted));
        }
        assert_eq!(vhd_path(Booted::Original), None);
    }

    #[test]
    fn other_disks() {
        for path in [
            r"\RewindTest\sessions\a.vhdx",
            r"\Rewind\sessions\c.vhdx",
            r"\Rewind\layers\x.vhdx",
            r"\Rewind\templates\0.vhdx",
            r"\other.vhdx",
            "",
        ] {
            assert_eq!(booted_from(path), None, "{path}");
        }
    }
}
