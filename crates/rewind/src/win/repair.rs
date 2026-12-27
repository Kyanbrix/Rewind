//! What `repair` does besides rebuilding the sessions.

use super::platform::Win;
use super::vhd::{self, Mounted};
use super::{files, system_drive, tree};
use anyhow::{Result, bail};
use rewind_core::engine;
use rewind_core::platform::Platform;
use rewind_core::status::Outcome;
use rewind_core::types::{Layer, Mode};
use std::fs;
use std::path::{Path, PathBuf};

pub fn run(win: &mut Win, restart: bool) -> Result<Outcome> {
    let first = engine::repair(win, false)?;
    if !first.ok {
        return Ok(first);
    }
    let note = match correct_rights(win) {
        Ok(true) => " The rights of drive C: were not those of the original Windows. They are now.",
        Ok(false) => "",
        // The sessions are repaired all the same.
        Err(e) => &format!(" The rights of drive C: could not be corrected: {e:#}."),
    };
    // Builds the sessions on the new layer, if there is one.
    let mut outcome = engine::repair(win, restart)?;
    outcome.message += note;
    Ok(outcome)
}

/// Copies from before setup did this let only administrators look into drive C:. A locked layer
/// must never change, so the correction goes into a new one. Returns whether it was needed.
fn correct_rights(win: &mut Win) -> Result<bool> {
    let mut state = win.load_state()?;
    let old = match state.mode {
        // Still open, and nothing is built on it.
        Mode::Maintenance(n) => return correct(&win.paths.layer(n), &win.config.keep_outside),
        Mode::Frozen(n) => n,
        Mode::Commit(_) => bail!("The last update is not locked in yet"),
    };
    if !state.places.is_empty() {
        bail!("This is not possible yet while other drives or folders are in Rewind");
    }
    let id = state.next_id();
    let file = win.paths.layer(id);
    files::delete(&win.paths.template(id))?;
    vhd::copy_child(&win.template(old)?, &file, &win.paths.layer(old))?;
    let corrected = correct(&file, &win.config.keep_outside);
    if !matches!(corrected, Ok(true)) {
        let deleted = files::delete(&file);
        return corrected.and_then(|_| deleted.map(|()| false));
    }
    // The same as an update that was just frozen. After a power cut the next start finishes it.
    state.layers.push(Layer {
        id,
        parent: Some(old),
    });
    state.mode = Mode::Commit(id);
    win.save_state(&state)?;
    Ok(true)
}

fn correct(file: &Path, keep_outside: &[String]) -> Result<bool> {
    tree::use_backup_rights()?;
    let original = PathBuf::from(format!(r"{}\", system_drive()));
    let disk = Mounted::open(file)?;
    let copy = disk.root().to_path_buf();
    let mut changed = tree::rights_of(&original)? != tree::rights_of(&copy)?
        || tree::attributes_of(&original)? != tree::attributes_of(&copy)?;
    if changed {
        tree::copy_root(&original, &copy)?;
    }
    for folder in keep_outside {
        let (target, link) = (original.join(folder), copy.join(folder));
        let is_there = target.is_dir() && fs::read_link(&link).is_ok();
        if is_there && tree::rights_of(&target)? != tree::rights_of(&link)? {
            tree::copy_rights(&target, &link)?;
            changed = true;
        }
    }
    disk.close()?;
    vhd::wait_until_closed(file)?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As in a copy that an older setup made. Needs administrator rights.
    #[test]
    fn a_new_layer_gets_the_rights_and_the_old_one_stays() {
        let folder = std::env::temp_dir().join(format!("rewind-layers-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (old, new) = (folder.join("layer-0.vhdx"), folder.join("layer-1.vhdx"));
        vhd::create_base(&old, 256).unwrap();
        vhd::create_child(&new, &old).unwrap();
        let before = fs::read(&old).unwrap();
        assert!(correct(&new, &[]).unwrap(), "a new disk has other rights");
        assert!(!correct(&new, &[]).unwrap(), "it was lost");
        assert!(before == fs::read(&old).unwrap(), "the old layer changed");
        fs::remove_dir_all(&folder).unwrap();
    }
}
