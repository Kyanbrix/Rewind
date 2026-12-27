//! The template for sessions that take only the space they use. It is an empty child of a layer in
//! which one setting is changed, so the layer itself, and every layer made from it, keeps the
//! setting of Windows.

use super::setup::{HIVES, with_hive};
use super::{files, is_admin, log, output_while, registry, step, system_command, vhd};
use crate::tool;
use anyhow::{Context, Result, bail, ensure};
use rewind_core::platform::CannotLock;
use rewind_core::store::Paths;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use std::{fs, io};

/// Every start copies it.
const BIGGEST: u64 = 512 << 20;

/// Makes `small` from `plain`, the empty child of `layer`. Also finds out whether the file system of
/// the layer is healthy, because nothing else has looked at it since it was shut down.
pub fn make(small: &Path, plain: &Path, layer: &Path) -> Result<()> {
    let new = files::temporary(small);
    vhd::copy_child(plain, &new, layer)?;
    let made = change_in_own_program(&new, layer).and_then(|()| {
        vhd::check_parent(&new, layer)?;
        let size = fs::metadata(&new)?.len();
        ensure!(size <= BIGGEST, "It is too big: {} MB", size >> 20);
        Ok(())
    });
    if made.is_err() {
        let _ = files::delete(&new);
    }
    made?;
    files::put(&new, small)
}

/// The first argument of the program that [`make`] starts.
pub const COMMAND: &str = "make-small";
const NOT_HEALTHY: u8 = 4;

/// A program that waits for Windows inside a disk cannot be stopped, and must not take the service
/// with it.
fn change_in_own_program(new: &Path, layer: &Path) -> Result<()> {
    /// Every step says something first. Windows 10 19045 often needs 3 minutes to close the disk.
    const LIMIT: Duration = Duration::from_secs(10 * 60);
    let pause = LIMIT + LIMIT;
    let out = tool::output(
        &mut own_program(new, layer)?,
        pause,
        LIMIT,
        tool::only_output,
        |_| {},
    )
    .context("Windows did not finish the work in the disk")?;
    let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
    match out.status.code() {
        Some(0) => Ok(()),
        Some(code) if code == i32::from(NOT_HEALTHY) => bail!(CannotLock(said)),
        code => bail!("The work in the disk failed with code {code:?}: {said}"),
    }
}

/// Whether [`make`] had to leave a program behind.
pub fn never_came_back(error: &anyhow::Error) -> bool {
    let error = error.chain().find_map(|e| e.downcast_ref::<io::Error>());
    error.is_some_and(|e| e.kind() == io::ErrorKind::TimedOut)
}

#[cfg(not(test))]
fn own_program(new: &Path, layer: &Path) -> Result<Command> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    let this = std::env::current_exe().context("Could not find this program")?;
    let mut command = Command::new(this);
    command
        .args([COMMAND.as_ref(), new.as_os_str(), layer.as_os_str()])
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(std::process::Stdio::null());
    Ok(command)
}

#[cfg(test)]
use tests::own_program;

/// What that program does. Returns its exit code.
pub fn run(files: &[OsString]) -> u8 {
    let result = match files {
        [new, layer] if is_admin() => {
            // The log is next to the folder with the disks.
            if let Some(root) = Path::new(layer).parent().and_then(Path::parent) {
                log::start(&Paths::new(root));
            }
            change(Path::new(new))
        }
        _ => Err(anyhow::anyhow!("Only Rewind starts this.")),
    };
    let Err(e) = result else {
        return 0;
    };
    eprintln!("{e:#}");
    if e.is::<CannotLock>() { NOT_HEALTHY } else { 1 }
}

fn change(new: &Path) -> Result<()> {
    vhd::change_twin(new, |root| {
        let hive = root.join(r"Windows\System32\config\SYSTEM");
        let hive = hive.to_string_lossy();
        step("Small sessions: changing the setting");
        with_hive(HIVES[0], &hive, |name| registry::let_disks_grow(name, true))?;
        step("Small sessions: reading the setting again");
        with_hive(HIVES[0], &hive, |name| {
            ensure!(registry::disks_grow(name), "The setting was lost");
            Ok(())
        })?;
        step("Small sessions: checking the files");
        let volume = root.to_string_lossy();
        let mut command = system_command("chkdsk.exe");
        command.arg(volume.trim_end_matches('\\'));
        if let Err(e) = output_while(command, "chkdsk.exe", Duration::from_secs(60), step) {
            log::note(&format!("{e:#}"));
            bail!(CannotLock(
                "Windows did not find the disk with these changes healthy.".into()
            ));
        }
        Ok(())
    })
}

#[cfg(test)]
pub mod tests {
    use super::super::vhd::{Attached, Mounted};
    use super::super::{disk, system_command};
    use super::*;
    use std::time::Instant;

    const FILES: [&str; 2] = ["REWIND_TEST_NEW", "REWIND_TEST_LAYER"];

    pub fn own_program(new: &Path, layer: &Path) -> Result<Command> {
        let mut command = only_this_test("win::small::tests::the_other_program")?;
        command.env(FILES[0], new).env(FILES[1], layer);
        Ok(command)
    }

    /// The test program again, for one ignored test.
    pub fn only_this_test(name: &str) -> Result<Command> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(["--exact", name, "--ignored", "--nocapture"]);
        Ok(command)
    }

    /// A small layer with the setting of Windows in it.
    pub fn as_setup_makes_it(layer: &Path, folder: &Path) {
        let letter = disk::free_letter().unwrap();
        let new = Attached::create(layer, folder, 256, &letter).unwrap();
        let config = format!(r"{letter}\Windows\System32\config");
        fs::create_dir_all(&config).unwrap();
        let (key, hive) = (r"HKCU\RewindTest", format!(r"{config}\SYSTEM"));
        let settings = format!(r"{key}\ControlSet001\Services\FsDepends\Parameters");
        let one = |key: &str, name| {
            reg(&["add", key, "/v", name, "/t", "REG_DWORD", "/d", "1", "/f"]);
        };
        one(&format!(r"{key}\Select"), "Default");
        one(&settings, "VirtualDiskExpandOnMount");
        reg(&["save", key, &hive, "/y"]);
        reg(&["delete", key, "/f"]);
        new.close().unwrap();
    }

    #[test]
    #[ignore = "only started by another test"]
    fn the_other_program() {
        if let [Some(new), Some(layer)] = FILES.map(std::env::var_os) {
            std::process::exit(run(&[new, layer]).into());
        }
    }

    fn reg(args: &[&str]) {
        let out = system_command("reg.exe").args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    /// As after a freeze: Windows runs from a disk with the same signature. Needs administrator rights.
    #[test]
    fn only_sessions_get_the_setting() {
        let folder = std::env::temp_dir().join(format!("rewind-small-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = |name: &str| folder.join(format!("{name}.vhdx"));
        let (layer, plain, small) = (file("layer"), file("plain"), file("small"));
        let (running, session) = (file("running"), file("session"));

        as_setup_makes_it(&layer, &folder);
        // A power cut in `create_template` can leave all of these, finished or not.
        for left in [&plain, &small] {
            fs::write(left, "old").unwrap();
            fs::write(files::temporary(left), "half").unwrap();
        }
        vhd::create_child(&plain, &layer).unwrap();
        files::set_read_only(&layer, true).unwrap();
        vhd::copy_child(&plain, &running, &layer).unwrap();
        let before = fs::read(&layer).unwrap();

        let windows = Mounted::open(&running).unwrap();
        let signature =
            |disk: &Mounted| disk::signature(disk::number(&disk.volume).unwrap()).unwrap();
        let own = signature(&windows);
        let start = Instant::now();
        make(&small, &plain, &layer).unwrap();
        let size = fs::metadata(&small).unwrap().len() >> 20;
        println!(
            "The small template took {:?} and has {size} MB",
            start.elapsed()
        );
        assert_eq!(signature(&windows), own, "the running disk was changed");
        windows.close().unwrap();
        vhd::wait_until_closed(&running).unwrap();

        vhd::copy_child(&small, &session, &layer).unwrap();
        let grows = |file: &Path| {
            let disk = Mounted::open(file).unwrap();
            assert_eq!(signature(&disk), own, "Windows would not start from it");
            let hive = disk.root().join(r"Windows\System32\config\SYSTEM");
            let mut found = false;
            with_hive(HIVES[0], &hive.to_string_lossy(), |name| {
                found = registry::disks_grow(name);
                Ok(())
            })
            .unwrap();
            disk.close().unwrap();
            vhd::wait_until_closed(file).unwrap();
            found
        };
        assert!(grows(&session));
        // A thawed layer is a copy of the plain one.
        assert!(!grows(&running));
        assert!(before == fs::read(&layer).unwrap(), "the layer was changed");
        files::set_read_only(&layer, false).unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }
}
