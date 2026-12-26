//! Runs `rewind.exe` and waits for its answer. Called from worker threads.

use crate::{
    model::{self, Failure, Finished},
    secret::Secret,
};
use rewind_core::status::{Outcome, Status};
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

pub trait Backend: Send + Sync {
    fn status(&self) -> Result<Status, Failure>;
    /// `passwords` are sent on standard input, one per line. They must never be in `args`, which
    /// every user of the PC can read. `progress` gets each readable line while the command runs.
    fn run(
        &self,
        args: &[String],
        passwords: &[Secret],
        progress: &mut dyn FnMut(String),
    ) -> Result<Outcome, Failure>;
    /// Runs a command after Windows has asked for an administrator. Its words cannot be read, only
    /// whether it worked. `Ok(false)` if the user said no.
    fn run_as_administrator(&self, args: &[String]) -> Result<bool, Failure>;
    fn is_administrator(&self) -> bool;
    /// Opens this window again with administrator rights, to add `folder` there. `Ok(false)` if the user said no.
    fn open_as_administrator(&self, folder: Option<&str>) -> Result<bool, Failure>;
    /// Asks the owner for a folder. `None` if they cancel.
    fn pick_folder(&self) -> Option<String>;
    /// A normal restart by Windows.
    fn restart(&self) -> Result<(), Failure>;
    /// How long Windows has been running.
    fn uptime(&self) -> Duration;
    fn caps_lock(&self) -> bool;
    /// Whether the note about the hidden tray icon still has to be shown.
    fn tray_note_wanted(&self) -> bool;
    fn tray_note_seen(&self);
}

pub struct Rewind {
    exe: PathBuf,
}

impl Rewind {
    /// Only the `rewind.exe` in our own folder is used, never one from PATH.
    pub fn next_to_this_program() -> Self {
        let mut exe = env::current_exe().unwrap_or_default();
        exe.set_file_name(format!("rewind{}", env::consts::EXE_SUFFIX));
        Self { exe }
    }

    fn execute(
        &self,
        args: &[String],
        passwords: &[Secret],
        line: &mut dyn FnMut(&str),
    ) -> Result<Finished, Failure> {
        let failed = |error: std::io::Error| Failure {
            message: if self.exe.exists() {
                "Rewind could not be started.".into()
            } else {
                "A part of Rewind is missing. Copy all Rewind files into the same folder and try \
                 again."
                    .into()
            },
            detail: Some(format!("{}\n{error}", self.exe.display())),
        };
        let mut command = Command::new(&self.exe);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(failed)?;
        let mut input = child.stdin.take().expect("stdin is piped");
        for password in passwords {
            // If it cannot be sent, `rewind.exe` has already stopped and its answer says why.
            let _ = input.write_all(password.as_str().as_bytes());
            let _ = input.write_all(b"\n");
        }
        drop(input);
        let mut errors = child.stderr.take().expect("stderr is piped");
        // Read on the side, or a command with a lot to say would block.
        let errors = thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = errors.read_to_end(&mut bytes);
            bytes
        });
        let mut output = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut stdout = String::new();
        let mut bytes = Vec::new();
        while output.read_until(b'\n', &mut bytes).is_ok_and(|n| n > 0) {
            let text = String::from_utf8_lossy(&bytes);
            line(&text);
            stdout.push_str(&text);
            bytes.clear();
        }
        let exit = child.wait().map_err(failed)?;
        let stderr = errors.join().unwrap_or_default();
        Ok(Finished {
            success: exit.success(),
            exit: exit.to_string(),
            stdout,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

impl Backend for Rewind {
    fn status(&self) -> Result<Status, Failure> {
        let args = ["status".to_owned(), "--json".to_owned()];
        model::read_status(&self.execute(&args, &[], &mut |_| {})?)
    }

    fn run(
        &self,
        args: &[String],
        passwords: &[Secret],
        progress: &mut dyn FnMut(String),
    ) -> Result<Outcome, Failure> {
        let done = self.execute(args, passwords, &mut |raw| {
            if let Some(line) = model::progress_line(raw) {
                progress(line);
            }
        })?;
        model::read_outcome(&done)
    }

    fn run_as_administrator(&self, args: &[String]) -> Result<bool, Failure> {
        system::run_as_administrator(&self.exe, &args.join(" ")).map_err(|detail| Failure {
            message: "Rewind could not prepare the original Windows.".into(),
            detail: Some(detail),
        })
    }

    fn is_administrator(&self) -> bool {
        system::is_elevated()
    }

    fn open_as_administrator(&self, folder: Option<&str>) -> Result<bool, Failure> {
        system::open_elevated_window(folder).map_err(|detail| Failure {
            message: "Rewind could not open as Windows administrator.".into(),
            detail: Some(detail),
        })
    }

    fn pick_folder(&self) -> Option<String> {
        system::pick_folder()
    }

    fn restart(&self) -> Result<(), Failure> {
        system::restart().map_err(|detail| Failure {
            message: "Windows did not restart. Restart this PC from the Start menu.".into(),
            detail: Some(detail),
        })
    }

    fn uptime(&self) -> Duration {
        system::uptime()
    }

    fn caps_lock(&self) -> bool {
        system::caps_lock()
    }

    fn tray_note_wanted(&self) -> bool {
        system::note_file().is_some_and(|file| !file.exists())
    }

    fn tray_note_seen(&self) {
        // If this fails, the note is only shown once more.
        if let Some(file) = system::note_file() {
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(file, []);
        }
    }
}

#[cfg(windows)]
use crate::win as system;

/// The real program only does something useful on Windows. This lets it open on Linux.
#[cfg(not(windows))]
mod system {
    use std::{
        path::{Path, PathBuf},
        time::Duration,
    };

    pub fn run_as_administrator(_: &Path, _: &str) -> Result<bool, String> {
        Err("This works only on Windows.".into())
    }

    pub fn is_elevated() -> bool {
        true
    }

    pub fn open_elevated_window(_: Option<&str>) -> Result<bool, String> {
        Err("This works only on Windows.".into())
    }

    pub fn pick_folder() -> Option<String> {
        None
    }

    pub fn restart() -> Result<(), String> {
        Err("This works only on Windows.".into())
    }

    pub fn uptime() -> Duration {
        Duration::MAX
    }

    pub fn caps_lock() -> bool {
        false
    }

    pub fn note_file() -> Option<PathBuf> {
        None
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::secret::Secret;

    fn shell(script: &str, lines: &mut Vec<String>) -> Result<Outcome, Failure> {
        let rewind = Rewind {
            exe: "/bin/sh".into(),
        };
        let passwords = [Secret::from("old päss"), Secret::from("new")];
        rewind.run(&["-c".into(), script.into()], &passwords, &mut |line| {
            lines.push(line)
        })
    }

    #[test]
    fn passes_on_progress_and_the_result() {
        let mut lines = Vec::new();
        let outcome = shell(
            r#"echo Copying; echo noise >&2; echo '{"ok":true,"message":"Done.","will_restart":false}'"#,
            &mut lines,
        );
        assert_eq!(outcome.unwrap().message, "Done.");
        assert_eq!(lines, ["Copying"]);
    }

    #[test]
    fn passwords_arrive_one_per_line_and_then_the_input_ends() {
        let mut lines = Vec::new();
        let script = r#"while read -r word; do echo "[$word]"; done; exit 1"#;
        assert!(shell(script, &mut lines).is_err());
        assert_eq!(lines, ["[old päss]", "[new]"]);
    }

    #[test]
    fn a_crash_is_reported_with_its_last_words() {
        let failure = shell(
            "echo half; echo 'disk is full' >&2; kill -9 $$",
            &mut Vec::new(),
        );
        assert!(
            failure
                .unwrap_err()
                .detail
                .unwrap()
                .contains("disk is full")
        );
    }

    #[test]
    fn a_lot_of_error_output_does_not_block() {
        let failure = shell("head -c 1000000 /dev/zero >&2; exit 3", &mut Vec::new());
        assert!(failure.is_err());
    }

    #[test]
    fn a_missing_program_is_explained() {
        let rewind = Rewind {
            exe: "/nowhere/rewind".into(),
        };
        let failure = rewind.status().unwrap_err();
        assert!(failure.message.contains("missing"));
        assert!(failure.detail.unwrap().contains("/nowhere/rewind"));
    }
}
