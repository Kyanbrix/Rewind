mod sim;

use rewind_core::engine;
use rewind_core::platform::Platform;
use rewind_core::status::Protection;
use rewind_core::types::{BootTarget, Booted, Session, State};
use sim::{Command, Rest, Sim, cut_everywhere, timeline};

fn frozen(content: &[u32]) -> Rest {
    Rest {
        thawed: false,
        content: content.iter().copied().collect(),
        places: Default::default(),
    }
}

fn thawed(content: &[u32]) -> Rest {
    Rest {
        thawed: true,
        content: content.iter().copied().collect(),
        places: Default::default(),
    }
}

fn run(sim: &mut Sim, command: Command) -> Rest {
    assert!(sim.command(command, true) && sim.restarting());
    sim.start().unwrap()
}

/// Thawed on a new layer, with `change` installed.
fn updating(mut sim: Sim, change: u32) -> Sim {
    run(&mut sim, engine::thaw);
    sim.install(change);
    sim
}

fn updated(sim: Sim, change: u32) -> Sim {
    let mut sim = updating(sim, change);
    run(&mut sim, engine::freeze);
    sim
}

fn from_original(mut sim: Sim) -> Sim {
    sim.start_from_menu(BootTarget::Original);
    sim
}

#[test]
fn normal_starts() {
    cut_everywhere(Sim::new(), None, frozen(&[]), frozen(&[]));
    cut_everywhere(updated(Sim::new(), 1), None, frozen(&[1]), frozen(&[1]));
    cut_everywhere(updating(Sim::new(), 1), None, thawed(&[1]), thawed(&[1]));
}

#[test]
fn thaw() {
    cut_everywhere(Sim::new(), Some(engine::thaw), frozen(&[]), thawed(&[]));
    cut_everywhere(
        updated(Sim::new(), 1),
        Some(engine::thaw),
        frozen(&[1]),
        thawed(&[1]),
    );
}

#[test]
fn freeze() {
    cut_everywhere(
        updating(Sim::new(), 1),
        Some(engine::freeze),
        thawed(&[1]),
        frozen(&[1]),
    );
    let second = updating(updated(Sim::new(), 1), 2);
    cut_everywhere(
        second,
        Some(engine::freeze),
        thawed(&[1, 2]),
        frozen(&[1, 2]),
    );
}

#[test]
fn discard() {
    let sim = updating(updated(Sim::new(), 1), 2);
    cut_everywhere(
        sim.clone(),
        Some(engine::discard),
        thawed(&[1, 2]),
        frozen(&[1]),
    );
    cut_everywhere(
        from_original(sim),
        Some(engine::discard),
        thawed(&[1, 2]),
        frozen(&[1]),
    );
}

#[test]
fn discard_before_the_restart_into_the_new_layer() {
    let mut sim = Sim::new();
    assert!(sim.command(engine::thaw, false));
    cut_everywhere(sim, Some(engine::discard), thawed(&[]), frozen(&[]));
}

#[test]
fn rollback() {
    let sim = updated(updated(Sim::new(), 1), 2);
    cut_everywhere(
        sim.clone(),
        Some(engine::rollback),
        frozen(&[1, 2]),
        frozen(&[1]),
    );
    cut_everywhere(
        from_original(sim),
        Some(engine::rollback),
        frozen(&[1, 2]),
        frozen(&[1]),
    );
}

#[test]
fn repair() {
    let frozen_pc = updated(Sim::new(), 1);
    cut_everywhere(
        from_original(frozen_pc),
        Some(engine::repair),
        frozen(&[1]),
        frozen(&[1]),
    );

    let thawed_pc = updating(updated(Sim::new(), 1), 2);
    cut_everywhere(
        from_original(thawed_pc.clone()),
        Some(engine::repair),
        thawed(&[1, 2]),
        thawed(&[1, 2]),
    );

    let mut committing = thawed_pc;
    assert!(committing.command(engine::freeze, false));
    cut_everywhere(
        from_original(committing),
        Some(engine::repair),
        frozen(&[1, 2]),
        frozen(&[1, 2]),
    );
}

#[test]
fn repair_after_a_locked_layer_was_started_by_hand() {
    let mut sim = updated(Sim::new(), 1);
    sim.start_from_menu(BootTarget::Layer(1));
    assert!(!engine::on_boot(&mut sim).unwrap().ok);
    sim.start();
    assert_eq!(sim.booted, Booted::Original);
    assert_eq!(run(&mut sim, engine::repair), frozen(&[1]));
}

#[test]
fn old_layers_are_deleted_once_nothing_uses_them() {
    let mut sim = updated(updated(Sim::new(), 1), 2);
    assert_eq!(sim.layer_files(), [0, 1, 2]);
    run(&mut sim, engine::rollback);
    assert_eq!(sim.layer_files(), [0, 1]);
    let mut sim = updating(sim, 3);
    run(&mut sim, engine::discard);
    assert_eq!(sim.layer_files(), [0, 1]);
}

#[test]
fn stops_when_the_boot_default_does_not_change() {
    let mut used = Sim::new();
    used.stuck_default = true;
    let mut thawing = Sim::new();
    thawing.stuck_default = true;
    assert!(thawing.command(engine::thaw, true));
    let mut committing = updating(Sim::new(), 1);
    committing.stuck_default = true;
    assert!(committing.command(engine::freeze, true));

    for mut sim in [used, thawing, committing] {
        let place = sim.booted;
        let target = match place {
            Booted::Session(s) => BootTarget::Session(s),
            Booted::Layer(id) => BootTarget::Layer(id),
            Booted::Original => BootTarget::Original,
        };
        for _ in 0..3 {
            sim.start_from_menu(target);
            assert!(engine::on_boot(&mut sim).unwrap().will_restart);
        }
        for _ in 0..2 {
            sim.start_from_menu(target);
            let outcome = engine::on_boot(&mut sim).unwrap();
            assert!(!outcome.ok && !outcome.will_restart);
            assert_eq!(
                engine::protection(&sim.state, place, true).0,
                Protection::Problem
            );
        }
    }
}

/// Long random histories, to reach combinations the tests above do not list.
#[test]
fn random_histories() {
    let mut seed = 1u64;
    let mut random = move |below: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    for _ in 0..300 {
        let mut sim = Sim::new();
        sim.plug_pulled = random(2) == 0;
        let mut rest = frozen(&[]);
        for step in 0..60 {
            if rest.thawed && random(2) == 0 {
                sim.install(step);
                rest.content.insert(step);
            }
            let original = random(4) == 0;
            let command: Option<Command> = match (rest.thawed, random(3)) {
                (_, 0) if original => Some(engine::repair),
                (true, 0) => Some(engine::discard),
                (true, 1) if !original => Some(engine::freeze),
                (false, 0) if sim.state.chain(sim.state.layer()).len() > 1 => {
                    Some(engine::rollback)
                }
                (false, 1) if !original => Some(engine::thaw),
                _ => None,
            };
            if original {
                sim = from_original(sim);
            }
            let command = command.map(|c| (c, random(2) == 0));
            let mut whole = sim.clone();
            let after = timeline(&mut whole, command).unwrap();
            for cut in 0..random(3) {
                sim.fuse = Some(random(25));
                timeline(&mut sim, if cut == 0 { command } else { None });
            }
            let cut = sim.fuse.take().is_some();
            let now = timeline(&mut sim, if cut { None } else { command }).unwrap();
            assert!(
                now == after || (cut && now == rest),
                "{now:?}, wanted {after:?} or {rest:?}"
            );
            rest = now;
        }
    }
}

#[test]
fn commands_refuse_the_wrong_place_and_change_nothing() {
    let unlocked = updating(Sim::new(), 1);
    let mut committing = unlocked.clone();
    assert!(committing.command(engine::freeze, false));
    let mut thawing = Sim::new();
    assert!(thawing.command(engine::thaw, false));
    let original = from_original(updated(Sim::new(), 1));

    let refused: [(&Sim, &[Command]); 5] = [
        (
            &Sim::new(),
            &[
                engine::freeze,
                engine::discard,
                engine::rollback,
                engine::repair,
            ],
        ),
        (&unlocked, &[engine::thaw, engine::rollback, engine::repair]),
        (
            &committing,
            &[
                engine::thaw,
                engine::freeze,
                engine::discard,
                engine::rollback,
                engine::repair,
            ],
        ),
        (
            &thawing,
            &[
                engine::thaw,
                engine::freeze,
                engine::rollback,
                engine::repair,
            ],
        ),
        (&original, &[engine::thaw, engine::freeze, engine::discard]),
    ];
    for (sim, commands) in refused {
        for command in commands {
            let mut sim = sim.clone();
            sim.ops = 0;
            let outcome = command(&mut sim, true).unwrap();
            assert!(!outcome.ok && !outcome.will_restart && !outcome.message.is_empty());
            assert_eq!(sim.ops, 0, "{}", outcome.message);
        }
    }
}

#[test]
fn status_tells_the_truth() {
    let show = |sim: &Sim| {
        let used = matches!(sim.booted, Booted::Session(_)) && sim.session_used().unwrap();
        engine::status(Some(&sim.state), sim.booted, used)
    };
    let mut sim = updated(Sim::new(), 1);
    let status = show(&sim);
    assert_eq!(
        (status.protection, status.problem),
        (Protection::Frozen, None)
    );
    assert_eq!(
        (status.layer, status.layer_count, status.can_roll_back),
        (Some(1), 2, true)
    );
    assert_eq!(status.next_boot, Some(BootTarget::Session(sim.state.fresh)));

    assert!(sim.command(engine::thaw, false));
    assert_eq!(show(&sim).protection, Protection::Problem);
    assert_eq!(show(&sim).next_boot, Some(BootTarget::Layer(2)));
    sim.start();
    assert_eq!(show(&sim).protection, Protection::Thawed);
    assert!(sim.command(engine::freeze, false));
    assert_eq!(show(&sim).protection, Protection::Finishing);

    // The service did not run: customers must not be told that the next start is clean.
    let state = State::installed();
    assert_eq!(
        engine::protection(&state, Booted::Session(Session::A), false).0,
        Protection::Problem
    );
    assert_eq!(
        engine::protection(&state, Booted::Session(Session::A), true).0,
        Protection::Problem
    );
    assert_eq!(
        engine::status(None, Booted::Original, false).protection,
        Protection::NotInstalled
    );
}

/// After a power cut the session that ran keeps its full size, until it is replaced.
#[test]
fn the_used_session_is_replaced_first() {
    let mut sim = Sim::new();
    sim.plug_pulled = true;
    for _ in 0..4 {
        sim.start_from_menu(BootTarget::Session(sim.state.fresh));
        assert_eq!(sim.full_disks(), 2);
        // Marking the running session comes first. A cut there must not let it pass as clean.
        let mut cut = sim.clone();
        cut.fuse = Some(2);
        assert!(engine::on_boot(&mut cut).is_err());
        assert_eq!(cut.full_disks(), 1);
        assert!(cut.session_used().unwrap());
        engine::on_boot(&mut sim).unwrap();
    }
}
