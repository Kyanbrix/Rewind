//! Runs `rewind.exe` and waits for its answer. Called from worker threads.

use crate::{
    accounts::{self, Accounts},
    model::{self, Failure, Finished},
    secret::Secret,
};
use rewind_core::status::{Outcome, Status};
use std::{
    env,
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long to read on after `rewind.exe` has ended. Its last words are already waiting then.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// Longer than any check on a slow PC. Without an end, nobody would ever check again.
const LONGEST_CHECK: Duration = Duration::from_secs(60);

/// What a running `rewind.exe` gives back.
enum Part {
    Line(Vec<u8>),
    Errors(Vec<u8>),
    /// One of the two outputs is closed.
    Closed,
    Exit(io::Result<ExitStatus>),
}

pub trait Backend: Send + Sync {
    fn status(&self) -> Result<Status, Failure>;
    /// What setup has to ask about the accounts of Windows. `None` if this `rewind.exe` does not
    /// know the question. Changes nothing.
    fn accounts(&self) -> Result<Option<Accounts>, Failure>;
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
    /// A normal restart by Windows. `rewind.exe` is asked first in the original Windows, because
    /// Windows would show its boot menu after a restart that `rewind.exe` does not know about.
    fn restart(&self, in_original: bool) -> Result<(), Failure>;
    /// How long Windows has been running.
    fn uptime(&self) -> Duration;
    fn caps_lock(&self) -> bool;
    /// Whether the note about the hidden tray icon still has to be shown.
    fn tray_note_wanted(&self) -> bool;
    fn tray_note_seen(&self);
}

pub struct Rewind {
    exe: PathBuf,
    /// How long a check of the state may take.
    limit: Option<Duration>,
}

/// Waits for the end. After `limit` it stops the program, so this is only for commands that change
/// nothing.
fn wait(mut child: Child, limit: Option<Duration>) -> io::Result<ExitStatus> {
    let Some(limit) = limit else {
        return child.wait();
    };
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        thread::sleep(Duration::from_millis(20));
    }
    // It can hang in Windows itself, so nothing waits for its end.
    let _ = child.kill();
    Err(ErrorKind::TimedOut.into())
}

impl Rewind {
    /// Only the `rewind.exe` in our own folder is used, never one from PATH.
    pub fn next_to_this_program() -> Self {
        let mut exe = env::current_exe().unwrap_or_default();
        exe.set_file_name(format!("rewind{}", env::consts::EXE_SUFFIX));
        Self {
            exe,
            limit: Some(LONGEST_CHECK),
        }
    }

    #[cfg(all(test, unix))]
    pub fn script(exe: PathBuf, script: &str) -> Self {
        // Another process writes the file. If this one did, the programs that other tests start at
        // the same moment could keep it open, and Linux does not run a file that is being written.
        let write = r#"printf '#!/bin/sh\n%s\n' "$1" > "$0" && chmod 755 "$0""#;
        let mut command = Command::new("/bin/sh");
        command.args(["-c", write]).arg(&exe).arg(script);
        assert!(command.status().unwrap().success());
        Self {
            exe,
            limit: Some(LONGEST_CHECK),
        }
    }

    fn execute(
        &self,
        args: &[String],
        passwords: &[Secret],
        line: &mut dyn FnMut(&str),
        limit: Option<Duration>,
    ) -> Result<Finished, Failure> {
        let failed = |error: io::Error| Failure {
            message: if self.exe.exists() {
                "Rewind could not be started.".into()
            } else {
                "A part of Rewind is missing. Copy all Rewind files into the same folder and try \
                 again."
                    .into()
            },
            detail: Some(format!("{}\n{error}", self.exe.display())),
            ..Default::default()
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
        let mut output = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let (sender, parts) = mpsc::channel();
        let send = sender.clone();
        thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(n @ 1..) = errors.read(&mut bytes) {
                let _ = send.send(Part::Errors(bytes[..n].to_vec()));
            }
            let _ = send.send(Part::Closed);
        });
        let send = sender.clone();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            while output.read_until(b'\n', &mut bytes).is_ok_and(|n| n > 0) {
                let _ = send.send(Part::Line(std::mem::take(&mut bytes)));
            }
            let _ = send.send(Part::Closed);
        });
        // The end of the program counts and not the end of its output. A program that it started,
        // such as DISM, keeps the output open for as long as it runs, also after a crash.
        thread::spawn(move || sender.send(Part::Exit(wait(child, limit))));

        let (mut stdout, mut stderr) = (String::new(), Vec::new());
        let mut exit = None;
        let mut open = 2;
        while open > 0 || exit.is_none() {
            let part = match &exit {
                None => parts.recv().ok(),
                Some((_, end)) => {
                    let left = LAST_WORDS.saturating_sub(Instant::elapsed(end));
                    parts.recv_timeout(left).ok()
                }
            };
            match part {
                Some(Part::Line(bytes)) => {
                    let text = String::from_utf8_lossy(&bytes);
                    line(&text);
                    stdout.push_str(&text);
                }
                Some(Part::Errors(bytes)) => stderr.extend(bytes),
                Some(Part::Closed) => open -= 1,
                Some(Part::Exit(Err(error))) if error.kind() == ErrorKind::TimedOut => {
                    return Err(Failure {
                        message: "Rewind took too long to check this PC.".into(),
                        ..Default::default()
                    });
                }
                Some(Part::Exit(status)) => {
                    exit = Some((status.map_err(failed)?, Instant::now()));
                }
                None => break,
            }
        }
        let (exit, _) = exit.expect("the loop only ends after the program");
        Ok(Finished {
            success: exit.success(),
            code: exit.code(),
            exit: exit.to_string(),
            stdout,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

impl Rewind {
    /// Whether it restarts the PC. An older one does not know the command.
    fn restart_by_rewind(&self) -> bool {
        let args = ["restart".to_owned(), "--json".to_owned()];
        // Never stopped, because it changes what Windows starts.
        let done = self.execute(&args, &[], &mut |_| {}, None);
        done.and_then(|done| model::read_outcome(&done))
            .is_ok_and(|outcome| outcome.will_restart)
    }
}

impl Backend for Rewind {
    fn status(&self) -> Result<Status, Failure> {
        let args = ["status".to_owned(), "--json".to_owned()];
        model::read_status(&self.execute(&args, &[], &mut |_| {}, self.limit)?)
    }

    fn accounts(&self) -> Result<Option<Accounts>, Failure> {
        let args = ["accounts".to_owned(), "--json".to_owned()];
        accounts::read(&self.execute(&args, &[], &mut |_| {}, self.limit)?)
    }

    fn run(
        &self,
        args: &[String],
        passwords: &[Secret],
        progress: &mut dyn FnMut(String),
    ) -> Result<Outcome, Failure> {
        let done = self.execute(
            args,
            passwords,
            &mut |raw| {
                if let Some(line) = model::progress_line(raw) {
                    progress(line);
                }
            },
            None,
        )?;
        model::read_outcome(&done)
    }

    fn run_as_administrator(&self, args: &[String]) -> Result<bool, Failure> {
        system::run_as_administrator(&self.exe, &args.join(" ")).map_err(|detail| Failure {
            message: "Rewind could not prepare the original Windows.".into(),
            detail: Some(detail),
            ..Default::default()
        })
    }

    fn is_administrator(&self) -> bool {
        system::is_elevated()
    }

    fn open_as_administrator(&self, folder: Option<&str>) -> Result<bool, Failure> {
        system::open_elevated_window(folder).map_err(|detail| Failure {
            message: "Rewind could not open as Windows administrator.".into(),
            detail: Some(detail),
            ..Default::default()
        })
    }

    fn pick_folder(&self) -> Option<String> {
        system::pick_folder()
    }

    fn restart(&self, in_original: bool) -> Result<(), Failure> {
        if in_original && system::is_elevated() && self.restart_by_rewind() {
            return Ok(());
        }
        system::restart().map_err(|detail| Failure {
            message: "Windows did not restart. Restart this PC from the Start menu.".into(),
            detail: Some(detail),
            ..Default::default()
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
            limit: None,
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
    fn a_crash_is_noticed_while_another_program_keeps_the_output_open() {
        let start = Instant::now();
        let mut lines = Vec::new();
        let failure = shell("echo Copying; sleep 20 & kill -9 $$", &mut lines).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(failure.message, model::STOPPED);
        assert_eq!(lines, ["Copying"]);
    }

    #[test]
    fn a_program_that_ends_well_but_without_an_answer_is_not_a_success() {
        for script in ["exit 0", "echo Copying", "exec >&-; exit 0"] {
            let failure = shell(script, &mut Vec::new()).unwrap_err();
            assert_eq!(failure.message, model::STOPPED, "{script}");
        }
    }

    #[test]
    fn an_exit_code_says_that_the_password_is_needed() {
        let answer = r#"echo '{"ok":false,"message":"In any words.","will_restart":false}'"#;
        let asks = |code: i32| {
            let failure = shell(&format!("{answer}; exit {code}"), &mut Vec::new());
            failure.unwrap_err().asks_password
        };
        assert!(asks(model::ASKS_PASSWORD));
        assert!(!asks(1));
    }

    #[test]
    fn a_check_that_hangs_ends_and_the_next_one_can_work() {
        let name = format!("rewind-ui-hang-{}", std::process::id());
        let exe = env::temp_dir().join(name);
        let mut rewind = Rewind::script(exe.clone(), "exec sleep 20");
        rewind.limit = Some(Duration::from_millis(300));
        let start = Instant::now();
        let failure = rewind.status().unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(failure.message.contains("too long"), "{failure:?}");
        std::fs::remove_file(exe).unwrap();
    }

    #[test]
    fn a_lot_of_error_output_does_not_block() {
        let failure = shell("head -c 1000000 /dev/zero >&2; exit 3", &mut Vec::new());
        assert!(failure.is_err());
    }

    #[test]
    fn windows_restarts_the_pc_if_rewind_does_not() {
        let restarts = |number: u32, script: &str| {
            let name = format!("rewind-ui-restart-{number}-{}", std::process::id());
            let exe = env::temp_dir().join(name);
            let rewind = Rewind::script(exe.clone(), script);
            let restarts = rewind.restart_by_rewind();
            // On Linux, Windows cannot help, so an error means that it was asked.
            assert_eq!(rewind.restart(true).is_ok(), restarts);
            assert!(
                rewind.restart(false).is_err(),
                "only in the original Windows"
            );
            std::fs::remove_file(exe).unwrap();
            restarts
        };
        let good =
            r#"[ "$*" = "restart --json" ] && echo '{"ok":true,"message":"","will_restart":true}'"#;
        assert!(restarts(1, good));
        assert!(!restarts(2, "exit 2"));
        let refused = r#"echo '{"ok":false,"message":"No.","will_restart":false}'; exit 1"#;
        assert!(!restarts(3, refused));
        let not_now = r#"echo '{"ok":true,"message":"Later.","will_restart":false}'"#;
        assert!(!restarts(4, not_now));
    }

    #[test]
    fn a_missing_program_is_explained() {
        let rewind = Rewind {
            exe: "/nowhere/rewind".into(),
            limit: None,
        };
        let failure = rewind.status().unwrap_err();
        assert!(failure.message.contains("missing"));
        assert!(failure.detail.unwrap().contains("/nowhere/rewind"));
    }
}
