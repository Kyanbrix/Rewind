//! What to do when the real disk fills up while Windows runs from a disk that grows on it.
//! If it gets full, Windows stops and may not start again. No Windows calls.

use crate::checks::{GB, make_room};
use std::time::Duration;

/// Below this, customers are asked to tell the staff.
const TELL_BELOW: u64 = 20 * GB;
/// All is well again. Higher than `WARN_BELOW`, or a problem would come and go.
pub const ENOUGH: u64 = 16 * GB;
/// Below this, a restart is announced, which gives the space of the session back.
const WARN_BELOW: u64 = 12 * GB;
/// Below this, there is no time left for a countdown.
const ACT_BELOW: u64 = 4 * GB;
/// Kept in a file and given back below `ACT_BELOW`, so that Windows survives until the restart.
/// Together about 7 GB: 14 seconds at the full speed of a SATA disk.
pub const RESERVE: u64 = 4 * GB;
/// Bytes per second that the fastest disk in these PCs (PCIe 3) can write.
const FASTEST: u64 = 7 * GB / 2;

const COUNTDOWN: Duration = Duration::from_secs(60);
const BETWEEN_NOTICES: Duration = Duration::from_secs(600);
/// In case `restart_helps` is wrong about what a restart gives back.
const BETWEEN_RESTARTS: Duration = Duration::from_secs(3600);
/// After a restart that Windows refused.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
pub struct Facts {
    /// Without what the page file can still take.
    pub free: u64,
    /// What a restart gives back: the changes of this session.
    pub back: u64,
    pub reserved: bool,
    pub thawed: bool,
    /// Time since the last restart that `Watch` asked for.
    pub last_restart: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Makes the reserve file.
    Reserve,
    /// Deletes it.
    Release,
    TellStaff,
    /// Tells the customer that the PC restarts after this time.
    Announce(Duration),
    Restart,
    /// Tells the owner, who is changing this PC and must not be interrupted.
    WarnOwner,
    /// A restart does not help.
    Stuck,
    /// Takes back `WarnOwner` or `Stuck`.
    Fine,
}

#[derive(Default)]
pub struct Watch {
    restart_at: Option<Duration>,
    restarting: bool,
    warned: bool,
    /// When, and how much was free.
    told: Option<(Duration, u64)>,
}

impl Watch {
    /// `now` counts from any fixed moment.
    pub fn next(&mut self, now: Duration, f: Facts) -> Vec<Step> {
        let mut steps = Vec::new();
        if f.free < ACT_BELOW && f.reserved {
            steps.push(Step::Release);
        }
        // Making it must not be what sets off the first notice.
        if f.free >= TELL_BELOW + RESERVE && !f.reserved {
            steps.push(Step::Reserve);
        }
        if self.restart_at.is_none() {
            if f.free < WARN_BELOW {
                if !f.thawed && restart_helps(f) {
                    self.restart_at = Some(now + COUNTDOWN);
                    if f.free >= ACT_BELOW {
                        steps.push(Step::Announce(COUNTDOWN));
                    }
                } else if !self.warned {
                    self.warned = true;
                    steps.push(if f.thawed {
                        Step::WarnOwner
                    } else {
                        Step::Stuck
                    });
                }
            } else if f.free >= ENOUGH && self.warned {
                self.warned = false;
                steps.push(Step::Fine);
            }
        }
        if let Some(at) = self.restart_at {
            if now >= at || (f.free < ACT_BELOW && !self.restarting) {
                self.restarting = true;
                self.restart_at = Some(now + RETRY);
                steps.push(Step::Restart);
            }
        } else if !f.thawed && (WARN_BELOW..TELL_BELOW).contains(&f.free) {
            // Again only if it got worse, or a disk that stays like this would disturb all day.
            let again = |(then, free): (Duration, u64)| {
                now >= then + BETWEEN_NOTICES && f.free + GB <= free
            };
            if self.told.is_none_or(again) {
                self.told = Some((now, f.free));
                steps.push(Step::TellStaff);
            }
        }
        steps
    }

    /// Until the next look. Even the fastest disk writes only a few GB in this time.
    pub fn pause(&self, free: u64) -> Duration {
        if self.restart_at.is_some() {
            Duration::from_millis(250)
        } else {
            Duration::from_secs((free.saturating_sub(WARN_BELOW) / FASTEST).clamp(1, 60))
        }
    }
}

/// Otherwise something else fills the disk, such as games, and the PC would restart for ever.
fn restart_helps(f: Facts) -> bool {
    let missing = if f.reserved { 0 } else { RESERVE };
    f.free + f.back >= ENOUGH + missing && f.last_restart.is_none_or(|ago| ago >= BETWEEN_RESTARTS)
}

pub fn staff_text(outside: &[String]) -> String {
    format!(
        "The disk is getting full. Please tell the staff now. If it gets fuller, this PC restarts. \
         Unsaved work and files that you saved on this PC are then wiped.{}",
        what_stays(outside)
    )
}

pub fn restart_text(outside: &[String]) -> String {
    format!(
        "The disk is almost full. Save your work now, online or on a USB stick. Unsaved work and \
         files that you saved on this PC are wiped at the restart. After that, you can use it again.{}",
        what_stays(outside)
    )
}

fn what_stays(outside: &[String]) -> String {
    let folders: Vec<_> = outside.iter().map(|f| format!(r"C:\{f}")).collect();
    match folders.split_last() {
        None => String::new(),
        Some((one, [])) => format!(" Files in {one} stay."),
        Some((last, others)) => format!(" Files in {} and {last} stay.", others.join(", ")),
    }
}

/// `rewind-ui.exe` shows the first sentence.
pub fn owner_text(free: u64) -> String {
    format!(
        "The disk is almost full. Only {} GB are free. Delete files now or stop what is being \
         installed. If the disk fills up, Windows stops and may not start again.",
        free / GB
    )
}

/// `rewind-ui.exe` looks for the first words.
pub fn stuck_text(free: u64, page_file: u64) -> String {
    format!(
        "The disk is too full. A restart does not help. {}",
        make_room(ENOUGH + page_file, free)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PC whose session gets bigger.
    struct Pc {
        now: Duration,
        watch: Watch,
        /// Without the reserve and the session.
        room: u64,
        session: u64,
        reserved: bool,
        thawed: bool,
        last_restart: Option<Duration>,
        /// How much too big the session seems.
        wrong: u64,
        lowest: u64,
        log: Vec<Step>,
    }

    impl Pc {
        fn new(room: u64) -> Pc {
            Pc {
                now: Duration::ZERO,
                watch: Watch::default(),
                room,
                session: 0,
                reserved: false,
                thawed: false,
                last_restart: None,
                wrong: 0,
                lowest: room,
                log: vec![],
            }
        }

        fn free(&self) -> u64 {
            let reserve = if self.reserved { RESERVE } else { 0 };
            self.room.saturating_sub(self.session + reserve)
        }

        fn write(&mut self, speed: u64, time: Duration) {
            self.now += time;
            self.session += (speed as f64 * time.as_secs_f64()) as u64;
            self.lowest = self.lowest.min(self.free());
        }

        /// One look and the pause after it. A restart takes `closing` until nothing writes.
        fn step(&mut self, speed: u64, closing: Duration) {
            let facts = Facts {
                free: self.free(),
                back: self.session + self.wrong,
                reserved: self.reserved,
                thawed: self.thawed,
                last_restart: self.last_restart.map(|then| self.now - then),
            };
            let steps = self.watch.next(self.now, facts);
            for step in &steps {
                match step {
                    Step::Reserve => self.reserved = true,
                    Step::Release => self.reserved = false,
                    _ => {}
                }
            }
            if steps.contains(&Step::Restart) {
                self.last_restart = Some(self.now);
                self.write(speed, closing);
                self.session = 0;
                self.watch = Watch::default();
            } else {
                self.write(speed, self.watch.pause(facts.free));
            }
            self.log.extend(steps);
        }

        fn count(&self, step: &Step) -> usize {
            self.log.iter().filter(|s| *s == step).count()
        }
    }

    const DAY: Duration = Duration::from_secs(24 * 3600);

    #[test]
    fn a_download_gets_all_notices_and_the_whole_countdown() {
        let mut pc = Pc::new(60 * GB);
        while pc.count(&Step::Restart) == 0 {
            pc.step(GB / 8, Duration::from_secs(10));
        }
        let expected = [
            Step::Reserve,
            Step::TellStaff,
            Step::Announce(COUNTDOWN),
            Step::Restart,
        ];
        assert_eq!(pc.log, expected);
        assert!(pc.lowest > 2 * GB, "{}", pc.lowest);
        pc.step(0, Duration::ZERO);
        assert_eq!(pc.log.len(), 4, "all is well after the restart");
    }

    #[test]
    fn fast_disks_restart_before_the_disk_is_full() {
        for (speed, closing) in [(GB / 2, 12), (GB, 6), (FASTEST, 1)] {
            for start in 30..60 {
                let mut pc = Pc::new(start * GB);
                while pc.count(&Step::Restart) == 0 {
                    pc.step(speed, Duration::from_secs(closing));
                }
                assert!(pc.lowest > 0, "{speed} from {start} GB");
                assert_eq!(pc.count(&Step::Release), 1);
            }
        }
    }

    /// Games fill it, so a restart gives almost nothing back.
    #[test]
    fn a_disk_that_stays_full_does_not_restart_the_pc() {
        for room in [0, 1, 3, 5, 11] {
            for reserved in [true, false] {
                let mut pc = Pc::new(room * GB);
                pc.reserved = reserved && pc.room >= RESERVE;
                pc.session = GB.min(pc.room / 2);
                while pc.now < DAY {
                    pc.step(0, Duration::ZERO);
                }
                assert_eq!(pc.count(&Step::Restart), 0, "{room} GB");
                assert_eq!(pc.count(&Step::Stuck), 1, "{room} GB");
            }
        }
    }

    #[test]
    fn a_wrong_guess_restarts_at_most_once_an_hour() {
        let mut pc = Pc::new(5 * GB);
        pc.wrong = 100 * GB;
        while pc.now < DAY {
            pc.step(0, Duration::from_secs(30));
        }
        let restarts = pc.count(&Step::Restart);
        assert!((1..=24).contains(&restarts), "{restarts}");
        assert!(pc.count(&Step::Stuck) > 0);
    }

    #[test]
    fn a_thawed_pc_is_never_restarted() {
        let mut pc = Pc::new(40 * GB);
        pc.thawed = true;
        while pc.free() > 0 {
            pc.step(GB / 4, Duration::ZERO);
        }
        let expected = [Step::Reserve, Step::WarnOwner, Step::Release];
        assert_eq!(pc.log, expected);
        pc.session = 0;
        pc.step(0, Duration::ZERO);
        assert_eq!(pc.log[3..], [Step::Reserve, Step::Fine]);
    }

    #[test]
    fn a_disk_that_stays_low_disturbs_once() {
        let mut pc = Pc::new(19 * GB);
        while pc.now < DAY {
            pc.step(0, Duration::ZERO);
        }
        assert_eq!(pc.log, [Step::TellStaff]);
        // 8 GB in 80 minutes.
        let mut pc = Pc::new(20 * GB);
        while pc.free() > WARN_BELOW + GB / 8 {
            pc.step(GB / 600, Duration::ZERO);
        }
        assert!((4..=8).contains(&pc.log.len()), "{:?}", pc.log);
    }

    #[test]
    fn looks_rarely_while_there_is_room() {
        let watch = Watch::default();
        let seconds = |free| watch.pause(free * GB).as_secs();
        assert_eq!([500, 82, 19, 13, 1].map(seconds), [60, 20, 2, 1, 1]);
    }

    #[test]
    fn the_texts_say_what_is_lost_and_what_stays() {
        let games = ["Games".to_string(), "Riot Games".to_string()];
        assert!(restart_text(&games).ends_with(r" Files in C:\Games and C:\Riot Games stay."));
        assert!(staff_text(&games[..1]).ends_with(r" Files in C:\Games stay."));
        assert!(staff_text(&[]).ends_with("are then wiped."));
        assert!(
            stuck_text(5 * GB, 0).starts_with("The disk is too full. A restart does not help.")
        );
        assert!(owner_text(5 * GB).starts_with("The disk is almost full. Only 5 GB are free."));
    }
}
