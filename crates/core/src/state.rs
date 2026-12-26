//! What to do at each start, as plain data. Nothing here touches the PC.

use crate::types::{BootTarget, Booted, Layer, LayerId, Mode, Session, State};

pub const MAX_AUTOMATIC_REBOOTS: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    MarkUsed,
    Refresh(Session, LayerId),
    CreateTemplate(LayerId),
    CreateLayer {
        id: LayerId,
        parent: LayerId,
    },
    DeleteLayer(LayerId),
    Save(State),
    SetDefault(BootTarget),
    Reboot,
    /// Stop and tell the owner.
    Problem(String),
}

impl State {
    /// A new install: layer 0, frozen, session A prepared for the first boot.
    pub fn installed() -> State {
        State {
            mode: Mode::Frozen(0),
            session_layer: 0,
            layers: vec![Layer {
                id: 0,
                parent: None,
            }],
            fresh: Session::A,
            used_boots: 0,
            places: Vec::new(),
            next_place: 0,
        }
    }

    /// The layer the mode is about.
    pub fn layer(&self) -> LayerId {
        let (Mode::Frozen(id) | Mode::Maintenance(id) | Mode::Commit(id)) = self.mode;
        id
    }

    pub fn next_id(&self) -> LayerId {
        self.layers.iter().map(|l| l.id + 1).max().unwrap_or(0)
    }

    pub fn parent(&self, id: LayerId) -> Option<LayerId> {
        self.layers.iter().find(|l| l.id == id)?.parent
    }

    /// The layer and everything beneath it, newest first.
    pub fn chain(&self, id: LayerId) -> Vec<LayerId> {
        std::iter::successors(Some(id), |&id| self.parent(id)).collect()
    }
}

/// The boot table. A session is always marked used before anything else, because from then on
/// it may hold changes, and a power cut must not let it pass as clean.
pub fn on_boot(state: &State, booted: Booted, session_used: bool) -> Vec<Action> {
    let mut actions = mark(booted, session_used);
    match (state.mode, booted) {
        (_, Booted::Original) => {}

        (Mode::Maintenance(n), Booted::Layer(id)) if id == n => {
            // After a power cut a session keeps its full size, and there is space for two disks.
            // Nothing needs the sessions until freeze or discard, which rebuild them.
            let refresh = |s| Action::Refresh(s, state.session_layer);
            actions.extend([refresh(Session::A), refresh(Session::B)]);
            if state.used_boots > 0 {
                actions.push(Action::Save(State {
                    used_boots: 0,
                    ..state.clone()
                }));
            }
        }
        (Mode::Maintenance(n), Booted::Session(s)) => {
            actions.push(Action::Refresh(s.other(), state.session_layer));
            restart_into(BootTarget::Layer(n), state.clone(), &mut actions)
        }
        (Mode::Maintenance(n), _) => {
            restart_into(BootTarget::Layer(n), state.clone(), &mut actions)
        }

        (Mode::Commit(_), Booted::Layer(_)) => restart_into(
            BootTarget::Session(state.fresh),
            state.clone(),
            &mut actions,
        ),
        (Mode::Commit(n), Booted::Session(s)) => {
            let locked = State {
                mode: Mode::Frozen(n),
                used_boots: 0,
                ..state.clone()
            };
            actions.extend([Action::CreateTemplate(n), Action::Save(locked.clone())]);
            switch_session(s, n, locked, &mut actions);
        }

        (Mode::Frozen(n), Booted::Layer(id)) => {
            if state.chain(n).contains(&id) {
                // Starting a locked layer writes to it, which breaks every disk made from it.
                actions.push(Action::SetDefault(BootTarget::Original));
                actions.push(Action::Problem(LOCKED_LAYER_STARTED.into()));
            } else {
                restart_into(
                    BootTarget::Session(state.fresh),
                    state.clone(),
                    &mut actions,
                );
            }
        }
        (Mode::Frozen(n), Booted::Session(s)) if session_used || state.session_layer != n => {
            switch_session(s, n, state.clone(), &mut actions);
        }
        (Mode::Frozen(n), Booted::Session(s)) => {
            let other = s.other();
            let mut next = State {
                fresh: other,
                used_boots: 0,
                ..state.clone()
            };
            actions.extend([Action::Refresh(other, n), Action::Save(next.clone())]);

            // Only here are both sessions known to be built on layer n.
            let keep = state.chain(n);
            let mut old: Vec<_> = state
                .layers
                .iter()
                .map(|l| l.id)
                .filter(|id| !keep.contains(id))
                .collect();
            old.sort_by(|a, b| b.cmp(a));
            if !old.is_empty() {
                // A thaw cut short may have left a file with the next id, on top of an old layer.
                actions.push(Action::DeleteLayer(state.next_id()));
                next.layers.retain(|l| keep.contains(&l.id));
                next.places.iter_mut().for_each(|p| p.forget_layers(&keep));
                actions.extend(old.into_iter().map(Action::DeleteLayer));
                actions.push(Action::Save(next));
            }
            // After the old layers are gone, because one of them can still have its full size.
            actions.push(Action::SetDefault(BootTarget::Session(other)));
        }
    }
    actions
}

pub const LOCKED_LAYER_STARTED: &str = "A locked layer was started directly, which damages the disks made from it. \
     Restart into the original Windows and run repair.";

pub const TOO_MANY_REBOOTS: &str = "The PC restarted by itself 3 times without reaching the right disk, so Rewind stopped. \
     Restart it once by hand. If this message comes back, start the original Windows and run repair.";

pub fn mark(booted: Booted, session_used: bool) -> Vec<Action> {
    match booted {
        Booted::Session(_) if !session_used => vec![Action::MarkUsed],
        _ => vec![],
    }
}

/// Leaves a session that must not be used for one freshly made from layer n.
fn switch_session(running: Session, n: LayerId, state: State, actions: &mut Vec<Action>) {
    let other = running.other();
    actions.push(Action::Refresh(other, n));
    restart_into(
        BootTarget::Session(other),
        State {
            fresh: other,
            session_layer: n,
            ..state
        },
        actions,
    );
}

fn restart_into(target: BootTarget, mut state: State, actions: &mut Vec<Action>) {
    let give_up = state.used_boots >= MAX_AUTOMATIC_REBOOTS;
    if !give_up {
        state.used_boots += 1;
    }
    actions.extend([Action::Save(state), Action::SetDefault(target)]);
    actions.push(if give_up {
        Action::Problem(TOO_MANY_REBOOTS.into())
    } else {
        Action::Reboot
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    use Session::{A, B};

    /// Layer 1 on layer 0, session A prepared.
    fn state(mode: Mode, session_layer: LayerId) -> State {
        let layers = vec![
            Layer {
                id: 0,
                parent: None,
            },
            Layer {
                id: 1,
                parent: Some(0),
            },
        ];
        State {
            mode,
            session_layer,
            layers,
            fresh: A,
            used_boots: 0,
            places: vec![],
            next_place: 0,
        }
    }

    #[test]
    fn frozen_unused_session_prepares_the_other() {
        let s = state(Mode::Frozen(1), 1);
        assert_eq!(
            on_boot(&s, Booted::Session(A), false),
            [
                MarkUsed,
                Refresh(B, 1),
                Save(State { fresh: B, ..s }),
                SetDefault(BootTarget::Session(B))
            ]
        );
    }

    #[test]
    fn frozen_used_session_restarts_into_the_other() {
        let s = state(Mode::Frozen(1), 1);
        let next = State {
            fresh: B,
            used_boots: 1,
            ..s.clone()
        };
        let expected = [
            Refresh(B, 1),
            Save(next),
            SetDefault(BootTarget::Session(B)),
            Reboot,
        ];
        assert_eq!(on_boot(&s, Booted::Session(A), true), expected);
    }

    #[test]
    fn used_session_stops_after_three_reboots_but_still_prepares_a_clean_start() {
        let s = State {
            used_boots: 3,
            ..state(Mode::Frozen(1), 1)
        };
        let next = State {
            fresh: B,
            ..s.clone()
        };
        let stop = Problem(TOO_MANY_REBOOTS.into());
        let expected = [
            Refresh(B, 1),
            Save(next),
            SetDefault(BootTarget::Session(B)),
            stop,
        ];
        assert_eq!(on_boot(&s, Booted::Session(A), true), expected);
    }

    #[test]
    fn frozen_session_of_another_layer_is_never_kept() {
        let s = state(Mode::Frozen(0), 1);
        let next = State {
            fresh: B,
            used_boots: 1,
            session_layer: 0,
            ..s.clone()
        };
        let expected = [
            MarkUsed,
            Refresh(B, 0),
            Save(next),
            SetDefault(BootTarget::Session(B)),
            Reboot,
        ];
        assert_eq!(on_boot(&s, Booted::Session(A), false), expected);
    }

    #[test]
    fn frozen_deletes_layers_nothing_uses() {
        let s = state(Mode::Frozen(0), 0);
        let saved = State {
            fresh: B,
            ..s.clone()
        };
        let trimmed = State {
            layers: vec![Layer {
                id: 0,
                parent: None,
            }],
            ..saved.clone()
        };
        let default = SetDefault(BootTarget::Session(B));
        assert_eq!(
            on_boot(&s, Booted::Session(A), false),
            [
                MarkUsed,
                Refresh(B, 0),
                Save(saved),
                DeleteLayer(2),
                DeleteLayer(1),
                Save(trimmed),
                default,
            ]
        );
    }

    #[test]
    fn frozen_layer_boots() {
        let locked = on_boot(&state(Mode::Frozen(1), 1), Booted::Layer(1), false);
        assert_eq!(
            locked,
            [
                SetDefault(BootTarget::Original),
                Problem(LOCKED_LAYER_STARTED.into())
            ]
        );

        let s = state(Mode::Frozen(0), 0);
        let next = State {
            used_boots: 1,
            ..s.clone()
        };
        let discarded = on_boot(&s, Booted::Layer(1), false);
        assert_eq!(
            discarded,
            [Save(next), SetDefault(BootTarget::Session(A)), Reboot]
        );
    }

    #[test]
    fn maintenance() {
        let s = state(Mode::Maintenance(1), 0);
        let refresh = [Refresh(A, 0), Refresh(B, 0)];
        assert_eq!(on_boot(&s, Booted::Layer(1), false), refresh);

        let counted = State {
            used_boots: 1,
            ..s.clone()
        };
        assert_eq!(
            on_boot(&counted, Booted::Layer(1), false),
            [Refresh(A, 0), Refresh(B, 0), Save(s.clone())]
        );
        assert_eq!(
            on_boot(&s, Booted::Session(A), false),
            [
                MarkUsed,
                Refresh(B, 0),
                Save(counted),
                SetDefault(BootTarget::Layer(1)),
                Reboot
            ]
        );
    }

    #[test]
    fn commit() {
        let s = state(Mode::Commit(1), 0);
        let counted = State {
            used_boots: 1,
            ..s.clone()
        };
        let default = SetDefault(BootTarget::Session(A));
        assert_eq!(
            on_boot(&s, Booted::Layer(1), false),
            [Save(counted.clone()), default, Reboot]
        );

        let locked = State {
            mode: Mode::Frozen(1),
            ..s.clone()
        };
        let next = State {
            fresh: B,
            session_layer: 1,
            used_boots: 1,
            ..locked.clone()
        };
        let default = SetDefault(BootTarget::Session(B));
        assert_eq!(
            on_boot(&counted, Booted::Session(A), false),
            [
                MarkUsed,
                CreateTemplate(1),
                Save(locked),
                Refresh(B, 1),
                Save(next),
                default,
                Reboot
            ]
        );
    }

    #[test]
    fn original_windows_is_left_alone() {
        for mode in [Mode::Frozen(1), Mode::Maintenance(1), Mode::Commit(1)] {
            assert_eq!(on_boot(&state(mode, 0), Booted::Original, false), []);
        }
    }
}
