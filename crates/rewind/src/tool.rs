//! Runs a program that can take very long, and tells now and then what it last said. Nobody knows
//! how long a copy takes on a slow disk, so only a program that says nothing and does nothing any
//! more is stopped.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// What a program has done so far, together with the programs that it started.
#[derive(Clone, Copy, Default)]
pub struct Work {
    pub processor: Duration,
    /// Read and written.
    pub bytes: u64,
}

impl Work {
    /// A program that is stuck can still wake up now and then, which takes a little processor time.
    fn is_progress_since(self, before: Work) -> bool {
        self.bytes != before.bytes || self.processor >= before.processor + Duration::from_secs(1)
    }
}

/// For a program that must say something to show that it is not stuck.
pub fn only_output(_: &Child) -> impl FnMut() -> Option<Work> + use<> {
    || Some(Work::default())
}

struct Life<L> {
    look: L,
    work: Option<Work>,
    counted: Work,
    last_sign: Instant,
    limit: Duration,
}

impl<L: FnMut() -> Option<Work>> Life<L> {
    /// A program whose work cannot be seen counts as working: stopping a copy that goes well is worse
    /// than waiting too long.
    fn is_over(&mut self) -> bool {
        self.work = (self.look)();
        if self.work.is_none_or(|w| w.is_progress_since(self.counted)) {
            self.counted = self.work.unwrap_or(self.counted);
            self.last_sign = Instant::now();
        }
        self.last_sign.elapsed() >= self.limit
    }

    fn gave_up(&self, state: &str) -> io::Error {
        let silent = minutes(self.last_sign.elapsed());
        let text = format!("Stopped waiting for it, no sign of life for {silent}: {state}");
        io::Error::new(io::ErrorKind::TimedOut, text)
    }

    fn so_far(&self) -> String {
        match self.work {
            None => ", its work cannot be seen".into(),
            Some(Work {
                processor: Duration::ZERO,
                bytes: 0,
            }) => String::new(),
            Some(w) => format!(
                ", {} s of processor time and {} MB so far",
                w.processor.as_secs(),
                w.bytes >> 20
            ),
        }
    }
}

/// Like `Command::output`, but calls `waiting` every `pause` until the program is done, and gives up
/// when it has said nothing and done nothing for `limit`. `watch` gets the new program and returns
/// how to see its work. A program that Windows cannot stop is left behind.
pub fn output<L: FnMut() -> Option<Work>>(
    command: &mut Command,
    pause: Duration,
    limit: Duration,
    watch: impl FnOnce(&Child) -> L,
    waiting: impl Fn(&str),
) -> io::Result<Output> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (send, said) = mpsc::channel();
    let out = collect(child.stdout.take().expect("it is piped"), send.clone());
    let errors = collect(child.stderr.take().expect("it is piped"), send);

    let start = Instant::now();
    let mut life = Life {
        look: watch(&child),
        work: Some(Work::default()),
        counted: Work::default(),
        last_sign: start,
        limit,
    };
    let mut next = start + pause;
    let mut last: Option<(String, Instant)> = None;
    loop {
        let wake = next.min(life.last_sign + limit);
        match said.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(text) => {
                life.last_sign = Instant::now();
                last = Some((text, life.last_sign));
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                let is_over = life.is_over();
                let said = match &last {
                    Some((text, when)) => {
                        format!("Last output, {} ago: {text}", minutes(when.elapsed()))
                    }
                    None => "No output yet".into(),
                };
                let time = minutes(start.elapsed());
                let state = format!("running for {time}{}. {said}", life.so_far());
                if is_over {
                    let _ = child.kill();
                    return Err(life.gave_up(&state));
                }
                if Instant::now() >= next {
                    waiting(&state);
                    next += pause;
                }
            }
        }
    }
    Ok(Output {
        status: end_of(&mut child, life)?,
        stdout: out.join().unwrap_or_default(),
        stderr: errors.join().unwrap_or_default(),
    })
}

/// A program can close its output and still not end.
fn end_of(
    child: &mut Child,
    mut life: Life<impl FnMut() -> Option<Work>>,
) -> io::Result<ExitStatus> {
    life.last_sign = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if life.last_sign.elapsed() >= life.limit && life.is_over() {
            let _ = child.kill();
            return Err(life.gave_up("it did not end"));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn minutes(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02} min", seconds / 60, seconds % 60)
}

/// Keeps everything, and sends the end of each piece.
fn collect(mut pipe: impl Read + Send + 'static, send: Sender<String>) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let (mut all, mut piece) = (Vec::new(), [0; 4096]);
        while let Ok(size @ 1..) = pipe.read(&mut piece) {
            all.extend(&piece[..size]);
            if let Some(text) = last_line(&piece[..size]) {
                let _ = send.send(text);
            }
        }
        all
    })
}

/// DISM shows its progress by writing over the same line.
fn last_line(piece: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(piece);
    let mut lines = text.split(['\r', '\n']).map(str::trim);
    let line = lines.rfind(|line| !line.is_empty())?;
    Some(line.chars().take(120).collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn run(script: &str, pause: u64) -> (Output, Vec<String>) {
        let notes = RefCell::new(vec![]);
        let mut command = Command::new("sh");
        let done = output(
            command.args(["-c", script]),
            Duration::from_millis(pause),
            Duration::from_secs(60),
            only_output,
            |note| notes.borrow_mut().push(note.to_string()),
        );
        (done.unwrap(), notes.into_inner())
    }

    #[test]
    fn a_long_wait_says_what_it_waits_for() {
        let (done, notes) = run(r"printf '[= 10%%]\r[== 20%%]\r'; sleep 1; echo end", 300);
        assert_eq!(done.stdout, b"[= 10%]\r[== 20%]\rend\n");
        assert!((2..=3).contains(&notes.len()), "{notes:?}");
        assert!(notes[0].ends_with("ago: [== 20%]"), "{notes:?}");
        let (_, notes) = run("sleep 1", 700);
        assert_eq!(notes, ["running for 0:00 min. No output yet"]);
    }

    #[test]
    fn only_a_silent_program_is_given_up() {
        let try_it = |script: &str| {
            let (pause, limit) = (Duration::from_secs(60), Duration::from_millis(500));
            let start = Instant::now();
            let mut command = Command::new("sh");
            let result = output(
                command.args(["-c", script]),
                pause,
                limit,
                only_output,
                |_| {},
            );
            (result, start.elapsed())
        };
        let (result, time) = try_it("echo closing the disk; exec sleep 20");
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            error.to_string().ends_with("ago: closing the disk"),
            "{error}"
        );
        assert!(time < Duration::from_secs(5));
        // Longer than the limit, but it goes on talking.
        let (result, time) = try_it("for i in 1 2 3 4 5; do echo $i; sleep 0.2; done");
        assert!(result.unwrap().status.success() && time > Duration::from_millis(900));
        // Its output ends before it does.
        let (result, time) = try_it("exec >&- 2>&-; exec sleep 20");
        assert!(result.is_err() && time < Duration::from_secs(5));
    }

    #[test]
    fn a_quick_program_is_like_before() {
        let (done, notes) = run("head -c 300000 /dev/zero; echo no >&2; exit 3", 60_000);
        assert_eq!((done.stdout.len(), done.status.code()), (300_000, Some(3)));
        assert_eq!(done.stderr, b"no\n");
        assert!(notes.is_empty());
    }

    #[test]
    fn a_silent_program_that_works_is_not_given_up() {
        let try_it = |script: &str, look: &mut dyn FnMut() -> Option<Work>| {
            let (pause, limit) = (Duration::from_millis(100), Duration::from_millis(500));
            let start = Instant::now();
            let mut command = Command::new("sh");
            let command = command.args(["-c", script]);
            let result = output(command, pause, limit, |_| look, |_| {});
            (result, start.elapsed())
        };
        let (silent, closed) = ("exec sleep 2", "exec >&- 2>&-; exec sleep 2");
        for script in [silent, closed] {
            let mut work = Work::default();
            let (result, _) = try_it(script, &mut || {
                work.bytes += 1;
                Some(work)
            });
            assert!(result.unwrap().status.success(), "{script}: it reads");
            let mut work = Work::default();
            let (result, _) = try_it(script, &mut || {
                work.processor += Duration::from_millis(1100);
                Some(work)
            });
            assert!(result.unwrap().status.success(), "{script}: it calculates");
            let (result, _) = try_it(script, &mut || None);
            assert!(result.unwrap().status.success(), "{script}: not seen");
            let mut work = Work::default();
            let (result, _) = try_it(script, &mut || {
                work.processor += Duration::from_millis(1);
                Some(work)
            });
            assert!(result.is_err(), "{script}: it only wakes up");
        }
        // It works for a second, and is stuck then.
        let start = Instant::now();
        let (result, time) = try_it("exec sleep 20", &mut || {
            Some(Work {
                bytes: start.elapsed().min(Duration::from_secs(1)).as_millis() as u64 + (5 << 20),
                ..Work::default()
            })
        });
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains("0 s of processor time and 5 MB so far"),
            "{error}"
        );
        assert!(time > Duration::from_millis(1400) && time < Duration::from_secs(5));
    }
}
