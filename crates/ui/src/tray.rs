//! What the icon by the clock shows and does. `win::tray` puts it on the taskbar.

#![cfg_attr(not(windows), allow(dead_code))]

use crate::{icon::Kind, model::State};
use std::time::Duration;

pub const OPEN: &str = "Open Rewind (staff only)";
pub const REMINDER_TITLE: &str = "This PC is THAWED";
pub const REMINDER: &str =
    "Do not let customers use it. When you finish, open Rewind and choose Freeze PC.";

pub fn icon(state: State) -> Kind {
    match state {
        State::Frozen => Kind::Frozen,
        State::Thawed => Kind::Thawed,
        State::Problem => Kind::Problem,
        _ => Kind::Busy,
    }
}

pub fn tip(state: State) -> &'static str {
    match state {
        State::Frozen => "FROZEN. Files saved on this PC are wiped at restart.",
        State::Thawed => "THAWED. Changes are kept. For staff only.",
        State::Problem => "Please tell the staff: this PC needs a check.",
        State::Saving | State::Restarting => "Saving. Do not switch off this PC.",
        State::Original => "Original Windows. For staff only.",
        State::NotSetUp => "Rewind is not set up on this PC.",
        State::Unknown | State::Checking | State::GettingReady => "Rewind is checking this PC.",
    }
}

/// The first line of the menu.
pub fn title(state: State) -> &'static str {
    match state {
        State::Frozen => "This PC is FROZEN",
        State::Thawed => "This PC is THAWED",
        State::Saving | State::Restarting => "This PC is saving changes",
        State::Problem => "This PC needs a check",
        State::Original => "Original Windows",
        State::NotSetUp => "Rewind is not set up",
        State::Unknown | State::Checking | State::GettingReady => "Checking this PC",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    LeftClick,
    LeftDoubleClick,
    RightClick,
    /// Enter, Space or the menu key while the icon has the focus.
    Keyboard,
    ReminderClick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Nothing,
    Menu,
    /// Open Rewind at the password screen.
    Open,
}

/// A left click alone never does anything. A menu that opens on the first click would get in the
/// way of Shift + double-click, and customers click on icons by accident.
pub fn answer(input: Input, shift: bool) -> Answer {
    match input {
        Input::LeftDoubleClick if shift => Answer::Open,
        Input::LeftClick | Input::LeftDoubleClick => Answer::Nothing,
        Input::RightClick | Input::Keyboard => Answer::Menu,
        Input::ReminderClick => Answer::Open,
    }
}

/// Decides when to remind staff that the PC is THAWED: at sign-in, then every 30 minutes.
#[derive(Debug, Default)]
pub struct Reminder {
    last: Option<Duration>,
}

impl Reminder {
    const EVERY: Duration = Duration::from_secs(30 * 60);

    /// `now` is any clock that only goes forward.
    pub fn is_due(&mut self, state: State, now: Duration) -> bool {
        if state != State::Thawed {
            return false;
        }
        let due = self
            .last
            .is_none_or(|last| now.saturating_sub(last) >= Self::EVERY);
        if due {
            self.last = Some(now);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [State; 10] = [
        State::Frozen,
        State::Thawed,
        State::Saving,
        State::NotSetUp,
        State::Original,
        State::Problem,
        State::Unknown,
        State::Checking,
        State::GettingReady,
        State::Restarting,
    ];

    #[test]
    fn only_frozen_looks_and_reads_frozen() {
        for state in ALL {
            for (kind, word, right) in [
                (Kind::Frozen, "FROZEN", state == State::Frozen),
                (Kind::Thawed, "THAWED", state == State::Thawed),
            ] {
                assert_eq!(icon(state) == kind, right, "{state:?}");
                assert_eq!(tip(state).contains(word), right, "{state:?}");
                assert_eq!(title(state).contains(word), right, "{state:?}");
            }
            assert!(
                tip(state).encode_utf16().count() < 128,
                "Windows cuts it off"
            );
        }
    }

    #[test]
    fn only_shift_and_a_double_click_open_rewind_from_the_icon() {
        use Input::*;
        for (input, plain, with_shift) in [
            (LeftClick, Answer::Nothing, Answer::Nothing),
            (LeftDoubleClick, Answer::Nothing, Answer::Open),
            (RightClick, Answer::Menu, Answer::Menu),
            (Keyboard, Answer::Menu, Answer::Menu),
            (ReminderClick, Answer::Open, Answer::Open),
        ] {
            assert_eq!(answer(input, false), plain, "{input:?}");
            assert_eq!(answer(input, true), with_shift, "{input:?} with Shift");
        }
    }

    #[test]
    fn staff_are_reminded_at_sign_in_and_every_30_minutes() {
        let mut reminder = Reminder::default();
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert!(!reminder.is_due(State::Checking, minutes(0)));
        assert!(reminder.is_due(State::Thawed, minutes(1)));
        assert!(!reminder.is_due(State::Thawed, minutes(30)));
        assert!(!reminder.is_due(State::Unknown, minutes(31)));
        assert!(reminder.is_due(State::Thawed, minutes(32)));
        assert!(!reminder.is_due(State::Frozen, minutes(90)));
    }
}
