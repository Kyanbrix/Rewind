use crate::places;
use crate::types::{DiskId, LayerId, Place, Session, State, Target};
use anyhow::{Context, Result, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Where Rewind keeps its files, all relative to one root folder.
#[derive(Debug, Clone)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Holds every disk that Windows starts from, and nothing else. The boot manager finds the
    /// parent of a disk only in the same folder.
    pub fn disks(&self) -> PathBuf {
        self.root.join("disks")
    }
    pub fn layer(&self, id: LayerId) -> PathBuf {
        self.disks().join(format!("layer-{id}.vhdx"))
    }
    pub fn template(&self, id: LayerId) -> PathBuf {
        self.disks().join(format!("template-{id}.vhdx"))
    }
    pub fn session(&self, session: Session) -> PathBuf {
        let name = match session {
            Session::A => "session-a.vhdx",
            Session::B => "session-b.vhdx",
        };
        self.disks().join(name)
    }
    pub fn state(&self) -> PathBuf {
        self.root.join("state.json")
    }
}

/// The file name in the parent path that is stored in a child disk. `None` if the parent is not
/// simply in the same folder as the child: the boot manager would not find it, and would start the
/// original Windows without a message.
pub fn parent_beside(stored: &str) -> Option<&str> {
    let name = stored.strip_prefix(r".\").unwrap_or(stored);
    let plain = !name.contains(['\\', '/', ':']) && !name.trim_matches(['.', ' ']).is_empty();
    plain.then_some(name)
}

/// The files of a drive or folder, on its real volume. For a folder on C:, `folder` is the copy.
#[derive(Debug, Clone)]
pub struct PlacePaths {
    folder: PathBuf,
}

impl PlacePaths {
    /// `volume` is the root of the real volume.
    pub fn new(volume: impl AsRef<Path>, place: &Place) -> Self {
        let rewind = volume.as_ref().join("Rewind");
        let id = place.id.to_string();
        let folder = match (&place.target, place.link) {
            (Target::Drive(_), _) => rewind.join("drive"),
            (Target::Folder(_), None) => rewind.join("folders").join(id),
            (Target::Folder(path), Some(link)) if link.setup => {
                volume.as_ref().join(path.get(3..).unwrap_or_default())
            }
            (Target::Folder(_), Some(_)) => rewind.join("outside").join(id),
        };
        Self { folder }
    }
    pub fn folder(&self) -> &Path {
        &self.folder
    }
    pub fn disk(&self, id: DiskId) -> PathBuf {
        self.folder.join(match id {
            0 => "base.vhdx".into(),
            id => format!("{id}.vhdx"),
        })
    }
    pub fn throwaway(&self) -> PathBuf {
        self.folder.join("throwaway.vhdx")
    }
    /// Where the original of a folder is moved aside.
    pub fn originals(&self) -> PathBuf {
        self.folder.join("originals")
    }
    pub fn returning(&self) -> PathBuf {
        self.folder.join("returning")
    }
}

pub fn load(path: &Path) -> Result<State> {
    let text = fs::read(path).with_context(|| format!("Could not read {}", path.display()))?;
    let damaged = || format!("{} is damaged", path.display());
    let state: State = serde_json::from_slice(&text).with_context(damaged)?;
    check(&state).with_context(damaged)?;
    Ok(state)
}

/// Leaves either the old or the new state on the disk, whenever the power goes.
pub fn save(path: &Path, state: &State) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    let write = || -> Result<()> {
        let mut file = File::create(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(state)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        // On Windows this also flushes the rename. Without it the boot default could change first.
        OpenOptions::new().write(true).open(path)?.sync_all()?;
        Ok(())
    };
    write().with_context(|| format!("Could not save {}", path.display()))
}

fn check(state: &State) -> Result<()> {
    let known = |id: LayerId| state.layers.iter().any(|l| l.id == id);
    for id in [state.layer(), state.session_layer] {
        ensure!(known(id), "layer {id} is not listed");
    }
    for layer in &state.layers {
        // Parents are always older, so a chain can never go in a circle.
        ensure!(
            layer.parent.is_none_or(|p| p < layer.id && known(p)),
            "layer {} has a wrong parent",
            layer.id
        );
    }
    places::check(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Layer, Mode};

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("rewind-store-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn saves_over_the_old_state_and_ignores_a_half_written_file() {
        let folder = Folder::new("save");
        let path = Paths::new(&folder.0).state();
        save(&path, &State::installed()).unwrap();
        fs::write(folder.0.join("state.json.tmp"), "{\"mode\":").unwrap();
        assert_eq!(load(&path).unwrap(), State::installed());

        let mut next = State::installed();
        next.layers.push(Layer {
            id: 1,
            parent: Some(0),
        });
        next.mode = Mode::Maintenance(1);
        save(&path, &next).unwrap();
        assert_eq!(load(&path).unwrap(), next);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
    }

    #[test]
    fn damaged_state_is_a_clear_error() {
        let folder = Folder::new("damaged");
        let path = Paths::new(&folder.0).state();
        assert!(
            load(&path)
                .unwrap_err()
                .to_string()
                .starts_with("Could not read")
        );

        let mut unlisted = State::installed();
        unlisted.mode = Mode::Frozen(7);
        let mut circle = State::installed();
        circle.layers[0].parent = Some(0);
        let json = |s: &State| serde_json::to_string(s).unwrap();
        for text in [
            String::new(),
            "\0\0\0\0".into(),
            "{}".into(),
            json(&unlisted),
            json(&circle),
        ] {
            fs::write(&path, &text).unwrap();
            assert!(
                load(&path)
                    .unwrap_err()
                    .to_string()
                    .ends_with("state.json is damaged"),
                "{text}"
            );
        }
    }

    #[test]
    fn state_from_before_drives_and_folders_still_loads() {
        let folder = Folder::new("old");
        let path = Paths::new(&folder.0).state();
        let old = r#"{ "mode": { "mode": "frozen", "layer": 0 }, "session_layer": 0,
            "layers": [{ "id": 0, "parent": null }], "fresh": "a", "used_boots": 0 }"#;
        fs::write(&path, old).unwrap();
        assert_eq!(load(&path).unwrap(), State::installed());
    }

    #[test]
    fn paths() {
        let paths = Paths::new("root");
        assert_eq!(paths.layer(3), Path::new("root/disks/layer-3.vhdx"));
        assert_eq!(paths.template(3), Path::new("root/disks/template-3.vhdx"));
        assert_eq!(
            paths.session(Session::A),
            Path::new("root/disks/session-a.vhdx")
        );
        assert_eq!(
            paths.session(Session::B),
            Path::new("root/disks/session-b.vhdx")
        );
    }

    #[test]
    fn parents_must_be_in_the_same_folder() {
        for good in ["layer-0.vhdx", r".\layer-0.vhdx"] {
            assert_eq!(parent_beside(good), Some("layer-0.vhdx"));
        }
        for bad in [
            "",
            ".",
            "..",
            r".\",
            r".\..",
            r".\.\layer-0.vhdx",
            r"..\layers\0.vhdx",
            r"..\layer-0.vhdx",
            r"disks\layer-0.vhdx",
            r".\disks\layer-0.vhdx",
            "disks/layer-0.vhdx",
            r"\layer-0.vhdx",
            r"C:\Rewind\disks\layer-0.vhdx",
            "C:layer-0.vhdx",
            r"\\?\Volume{1}\Rewind\disks\layer-0.vhdx",
        ] {
            assert_eq!(parent_beside(bad), None, "{bad}");
        }
    }
}
