//! Messages of the service that cannot wait, such as a disk that is almost full. The service writes
//! them to the registry, and the program with the tray icon shows them (`win::notice`).

#![cfg_attr(not(windows), allow(dead_code))]

use std::{borrow::Cow, time::Duration};

/// A message for staff is old after this time, for a tray icon that starts late.
const OLD: Duration = Duration::from_secs(120);
/// How long the message for staff stays. It may cover a part of a game.
const STAFF: Duration = Duration::from_secs(20);
/// If the restart does not come, the message goes away.
const NO_RESTART: Duration = Duration::from_secs(60);
/// The sound comes again at these times before the restart.
const SOUNDS: [u64; 2] = [30, 10];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The customer should tell the staff.
    Staff,
    /// This PC restarts soon.
    Restart,
    /// For staff who are changing this PC.
    Thawed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: Kind,
    /// Since Windows started: when the restart comes, or when the message was written.
    pub time: Duration,
    pub text: String,
}

impl Notice {
    /// Three lines: kind, time in milliseconds and text. `None` for an empty value, which means
    /// that there is nothing to show, and for anything unknown.
    pub fn read(value: &str) -> Option<Self> {
        let mut lines = value.lines();
        let kind = match lines.next()?.trim() {
            "staff" => Kind::Staff,
            "restart" => Kind::Restart,
            "thawed" => Kind::Thawed,
            _ => return None,
        };
        let time = Duration::from_millis(lines.next()?.trim().parse().ok()?);
        let text = lines.next()?.trim();
        (!text.is_empty()).then(|| Self {
            kind,
            time,
            text: text.to_owned(),
        })
    }

    pub fn title(&self, now: Duration) -> Cow<'static, str> {
        match self.kind {
            Kind::Staff => "Please tell the staff".into(),
            Kind::Thawed => "The disk is almost full".into(),
            Kind::Restart => match self.seconds_left(now) {
                0 => "This PC restarts now".into(),
                1 => "This PC restarts in 1 second".into(),
                seconds => format!("This PC restarts in {seconds} seconds").into(),
            },
        }
    }

    /// Rounded up, so that it says 0 only when the time is over.
    fn seconds_left(&self, now: Duration) -> u64 {
        self.time.saturating_sub(now).as_millis().div_ceil(1000) as u64
    }

    fn is_over(&self, now: Duration) -> bool {
        let age = now.saturating_sub(self.time);
        match self.kind {
            Kind::Restart => age >= NO_RESTART,
            Kind::Staff | Kind::Thawed => age >= OLD,
        }
    }

    /// The restart cannot be stopped, so its message stays.
    pub fn can_be_closed(&self) -> bool {
        self.kind != Kind::Restart
    }
}

/// What the window has to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Open the window, or put a new message into it, with a sound.
    Open,
    /// Draw the title again.
    Count {
        sound: bool,
    },
    Close,
}

/// The message that is shown, if there is one.
#[derive(Debug, Default)]
pub struct Shown {
    pub notice: Option<Notice>,
    since: Duration,
    /// The last one, open or closed. The registry changes for other reasons too.
    last: Option<Notice>,
    seconds: u64,
}

impl Shown {
    /// The service has changed something. `value` is `None` if nothing is there.
    pub fn read(&mut self, value: Option<&str>, now: Duration) -> Step {
        let notice = value.and_then(Notice::read);
        if notice.is_some() && notice == self.last {
            return Step::Nothing;
        }
        self.last.clone_from(&notice);
        match notice.filter(|notice| !notice.is_over(now)) {
            Some(notice) => {
                self.seconds = notice.seconds_left(now);
                self.notice = Some(notice);
                self.since = now;
                Step::Open
            }
            None => self.close(),
        }
    }

    /// Once a second while the window is open.
    pub fn tick(&mut self, now: Duration) -> Step {
        let Some(notice) = &self.notice else {
            return Step::Nothing;
        };
        match notice.kind {
            Kind::Thawed => Step::Nothing,
            Kind::Staff if now.saturating_sub(self.since) >= STAFF => self.close(),
            Kind::Staff => Step::Nothing,
            Kind::Restart if notice.is_over(now) => self.close(),
            Kind::Restart => {
                let before = std::mem::replace(&mut self.seconds, notice.seconds_left(now));
                let sound = SOUNDS.iter().any(|at| before > *at && self.seconds <= *at);
                if before == self.seconds {
                    Step::Nothing
                } else {
                    Step::Count { sound }
                }
            }
        }
    }

    pub fn close(&mut self) -> Step {
        match self.notice.take() {
            Some(_) => Step::Close,
            None => Step::Nothing,
        }
    }
}

/// Made-up messages, to look at the window without a full disk.
pub fn demo(kind: &str, now: Duration) -> Option<String> {
    let (time, text) = match kind {
        "staff" => (
            now,
            r"The disk is getting full. Please tell the staff now. If it gets fuller, this PC restarts. Unsaved work and files that you saved on this PC are then wiped. Files in C:\Games stay.",
        ),
        "restart" => (
            now + Duration::from_secs(60),
            r"The disk is almost full. Save your work now, online or on a USB stick. Unsaved work and files that you saved on this PC are wiped at the restart. After that, you can use it again. Files in C:\Games stay.",
        ),
        "thawed" => (
            now,
            "The disk is almost full. Only 11 GB are free. Delete files now or stop what is being installed. If the disk fills up, Windows stops and may not start again.",
        ),
        _ => return None,
    };
    Some(format!("{kind}\n{}\n{text}", time.as_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn value(kind: &str, seconds: u64) -> String {
        format!("{kind}\n{}\nThe disk is almost full.", seconds * 1000)
    }

    #[test]
    fn only_a_complete_message_of_a_known_kind_is_shown() {
        let good = Notice::read(&value("restart", 5)).unwrap();
        assert_eq!((good.kind, good.time), (Kind::Restart, S(5)));
        assert_eq!(good.text, "The disk is almost full.");
        let windows_lines = value("staff", 5).replace('\n', "\r\n");
        assert!(Notice::read(&windows_lines).is_some());
        for bad in [
            "",
            "staff",
            "staff\n5",
            "staff\n5\n",
            "staff\nsoon\nText",
            "staff\n-5\nText",
            "later\n5\nText",
        ] {
            assert_eq!(Notice::read(bad), None, "{bad:?}");
        }
        for kind in ["staff", "restart", "thawed"] {
            assert!(Notice::read(&demo(kind, S(9)).unwrap()).is_some());
        }
    }

    #[test]
    fn a_restart_counts_down_with_a_sound_at_30_and_10_seconds() {
        let mut shown = Shown::default();
        assert_eq!(shown.read(Some(&value("restart", 160)), S(100)), Step::Open);
        let title = |shown: &Shown, now| shown.notice.as_ref().unwrap().title(now).into_owned();
        assert_eq!(title(&shown, S(100)), "This PC restarts in 60 seconds");
        let mut sounds = vec![];
        for second in 101..=160 {
            match shown.tick(S(second)) {
                Step::Count { sound: true } => sounds.push(160 - second),
                Step::Count { sound: false } => {}
                other => panic!("{other:?} at {second}"),
            }
        }
        assert_eq!(sounds, [30, 10]);
        assert_eq!(title(&shown, S(159)), "This PC restarts in 1 second");
        assert_eq!(title(&shown, S(160)), "This PC restarts now");
        assert_eq!(shown.tick(S(219)), Step::Nothing, "still says now");
        assert_eq!(shown.tick(S(220)), Step::Close, "it did not restart");
        assert_eq!(shown.tick(S(221)), Step::Nothing);
    }

    #[test]
    fn a_late_timer_does_not_skip_a_sound() {
        let mut shown = Shown::default();
        shown.read(Some(&value("restart", 60)), S(0));
        shown.tick(S(28));
        assert_eq!(shown.tick(S(33)), Step::Count { sound: true });
        assert_eq!(shown.tick(S(34)), Step::Count { sound: false });
    }

    #[test]
    fn the_message_for_staff_goes_away_and_the_one_for_a_thawed_pc_stays() {
        let mut shown = Shown::default();
        shown.read(Some(&value("staff", 100)), S(101));
        assert_eq!(shown.tick(S(120)), Step::Nothing);
        assert_eq!(shown.tick(S(121)), Step::Close);
        shown.read(Some(&value("thawed", 200)), S(200));
        assert_eq!(shown.tick(S(9000)), Step::Nothing);
        assert_eq!(shown.close(), Step::Close);
    }

    #[test]
    fn the_same_message_comes_once_and_a_new_time_makes_it_new() {
        let mut shown = Shown::default();
        let first = value("staff", 100);
        assert_eq!(shown.read(Some(&first), S(100)), Step::Open);
        assert_eq!(shown.read(Some(&first), S(101)), Step::Nothing);
        shown.close();
        assert_eq!(shown.read(Some(&first), S(102)), Step::Nothing, "closed");
        assert_eq!(shown.read(Some(&value("staff", 700)), S(700)), Step::Open);
        // Something worse replaces it.
        assert_eq!(shown.read(Some(&value("restart", 770)), S(710)), Step::Open);
        assert_eq!(shown.read(Some(""), S(711)), Step::Close);
        assert_eq!(shown.read(None, S(712)), Step::Nothing);
    }

    #[test]
    fn a_tray_that_starts_late_shows_no_old_message() {
        let late = |kind: &str| Shown::default().read(Some(&value(kind, 100)), S(230));
        for kind in ["staff", "thawed", "restart"] {
            assert_eq!(late(kind), Step::Nothing, "{kind}");
        }
        let mut shown = Shown::default();
        assert_eq!(shown.read(Some(&value("staff", 100)), S(140)), Step::Open);
        assert_eq!(
            shown.tick(S(159)),
            Step::Nothing,
            "20 s from when it was shown"
        );
    }
}
