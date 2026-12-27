mod sim;

use rewind_core::engine;
use rewind_core::platform::Platform;
use rewind_core::status::{Protection, Service};
use rewind_core::types::{BootTarget, Booted, Mode, Session, State};
use sim::{
    Answer, Command, Rest, Sim, Sweep, check_no_way_back, cut_everywhere, cuts, cuts_in, distinct,
    settle, settle_once, timeline,
};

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
                engine::protection(&sim.state, place, Service::Done).0,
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
            sim.cannot_lock = rest.thawed && !original && random(3) == 0;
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
    let show = |sim: &Sim| engine::status(Some(&sim.state), sim.booted, sim.service);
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
        engine::protection(&state, Booted::Session(Session::A), Service::Working).0,
        Protection::Problem
    );
    assert_eq!(
        engine::protection(&state, Booted::Session(Session::A), Service::Done).0,
        Protection::Problem
    );
    assert_eq!(
        engine::status(None, Booted::Original, Service::Working).protection,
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

/// A thawed layer that cannot be locked in is thawed again, with the reason, and stays like that.
#[test]
fn a_freeze_that_fails() {
    for first in [Sim::new(), updated(Sim::new(), 1)] {
        let content = if first.layer_files().len() > 1 {
            &[1, 2][..]
        } else {
            &[2]
        };
        let mut sim = updating(first, 2);
        sim.cannot_lock = true;
        cut_everywhere(
            sim.clone(),
            Some(engine::freeze),
            thawed(content),
            thawed(content),
        );

        assert_eq!(run(&mut sim, engine::freeze), thawed(content));
        for _ in 0..4 {
            assert_eq!(sim.start(), Some(thawed(content)));
            let status = engine::status(Some(&sim.state), sim.booted, sim.service);
            assert_eq!(
                (status.protection, status.problem),
                (Protection::Thawed, None)
            );
            let warning = status.warning.unwrap();
            assert!(
                warning.contains("THAWED again")
                    && warning.contains("freeze this PC again")
                    && warning.contains("errors in its files")
            );
        }

        // The state says so until the owner does something about it.
        let mut dropped = sim.clone();
        run(&mut dropped, engine::discard);
        assert_eq!(dropped.state.not_locked, None);
        sim.install(3);
        sim.cannot_lock = false;
        let content = [content, &[3]].concat();
        cut_everywhere(
            sim.clone(),
            Some(engine::freeze),
            thawed(&content),
            frozen(&content),
        );
        run(&mut sim, engine::freeze);
        assert_eq!(sim.state.not_locked, None);
    }
}

#[test]
fn a_freeze_that_fails_during_repair() {
    let mut sim = updating(updated(Sim::new(), 1), 2);
    assert!(sim.command(engine::freeze, false));
    let mut sim = from_original(sim);
    sim.cannot_lock = true;
    let both = thawed(&[1, 2]);
    cut_everywhere(
        sim.clone(),
        Some(engine::repair),
        both.clone(),
        both.clone(),
    );
    let outcome = engine::repair(&mut sim, false).unwrap();
    assert!(
        outcome.message.contains("errors in its files"),
        "{}",
        outcome.message
    );
    assert_eq!(sim.start(), Some(both));

    // A layer that is already locked in stays as it was.
    let mut locked = from_original(updated(Sim::new(), 1));
    locked.cannot_lock = true;
    let state = locked.state.clone();
    assert!(engine::repair(&mut locked, false).is_err());
    assert_eq!(locked.state, state);
    assert_eq!(locked.start(), Some(frozen(&[1])));
}

/// The template was made, but the power went before that was saved, and now it fails.
#[test]
fn a_freeze_that_fails_the_second_time() {
    let mut start = updating(Sim::new(), 1);
    assert!(start.command(engine::freeze, false));
    for cut in 0..8 {
        let mut sim = start.clone();
        sim.fuse = Some(cut);
        assert!(sim.start().is_none());
        sim.fuse = None;
        sim.cannot_lock = true;
        let locked = matches!(sim.state.mode, Mode::Frozen(_));
        let expected = if locked { frozen(&[1]) } else { thawed(&[1]) };
        if !locked {
            cut_everywhere(sim.clone(), None, expected.clone(), expected.clone());
        }
        assert_eq!(sim.start(), Some(expected), "cut {cut}");
    }
}

#[test]
fn a_state_file_from_before_this_field_still_loads() {
    let mut old = serde_json::to_value(State::installed()).unwrap();
    old.as_object_mut().unwrap().remove("not_locked").unwrap();
    assert_eq!(
        serde_json::from_value::<State>(old).unwrap(),
        State::installed()
    );
}

fn cuts_without_way_back(start: &Sim) -> Vec<Sim> {
    distinct(cuts_in(start, |sim| {
        sim.start_without_way_back();
    }))
}

/// A layer that can neither be locked in nor started again. The PC waits for the owner.
#[test]
fn a_failed_freeze_without_room_for_the_way_back() {
    let mut ordered = updating(updated(Sim::new(), 1), 2);
    assert!(ordered.command(engine::freeze, false));
    // The power went while the small template was made, and before the finished one was saved.
    let [half, whole] = [3, 4].map(|cut| {
        let mut sim = ordered.clone();
        sim.fuse = Some(cut);
        assert!(sim.start().is_none());
        sim.fuse = None;
        assert!(matches!(sim.state.mode, Mode::Commit(2)));
        sim
    });
    assert_eq!(half.has_templates(2), (true, false));
    assert_eq!(whole.has_templates(2), (true, true));

    let mut found = vec![];
    for mut start in [ordered, half, whole] {
        (start.cannot_lock, start.no_room) = (true, true);
        for plug_pulled in [false, true] {
            start.plug_pulled = plug_pulled;
            found.extend(cuts_without_way_back(&start));
        }
    }
    for (cannot_lock, no_room, rest) in [
        (false, false, frozen(&[1, 2])),
        (false, true, frozen(&[1, 2])),
        (true, false, thawed(&[1, 2])),
    ] {
        let end = |sim: &Sim| {
            let mut sim = sim.clone();
            (sim.cannot_lock, sim.no_room) = (cannot_lock, no_room);
            sim
        };
        for twice in distinct(found.iter().flat_map(cuts_without_way_back).collect()) {
            let mut sim = end(&twice);
            assert_eq!(sim.start().as_ref(), Some(&rest));
            assert_eq!(sim.start().as_ref(), Some(&rest));
        }
        // The sweep does both.
        let any_plug = |sim: &Sim| {
            let mut sim = end(sim);
            sim.plug_pulled = false;
            sim
        };
        for once in distinct(found.iter().map(any_plug).collect()) {
            cut_everywhere(once, None, rest.clone(), rest.clone());
        }
    }
}

#[test]
fn a_repair_without_room_for_the_way_back() {
    let mut sim = updating(updated(Sim::new(), 1), 2);
    assert!(sim.command(engine::freeze, false));
    (sim.cannot_lock, sim.no_room) = (true, true);
    let mut started = sim.clone();
    assert!(started.start_without_way_back());
    for start in [from_original(sim), from_original(started)] {
        for restart in [true, false] {
            for cut in (0..8).map(Some).chain([None]) {
                let mut sim = start.clone();
                sim.fuse = cut;
                let error = engine::repair(&mut sim, restart).unwrap_err();
                if cut.is_none() {
                    check_no_way_back(&error);
                }
                assert_eq!(sim.state, start.state);
                assert!(!sim.restarting());
                sim.fuse = None;
                // Also shows that the default is a session as before.
                assert!(sim.clone().start_without_way_back());
            }
        }
        let mut sim = start;
        sim.no_room = false;
        let both = thawed(&[1, 2]);
        cut_everywhere(sim, Some(engine::repair), both.clone(), both);
    }
}

/// After a cut somebody can get into the original Windows, and repair or go back there.
#[test]
fn commands_from_the_original_after_a_cut() {
    let one = updated(Sim::new(), 1);
    let two = updating(one.clone(), 2);
    let mut committing = two.clone();
    assert!(committing.command(engine::freeze, false));
    for (start, command) in [
        (&one, Some(engine::thaw as Command)),
        (&two, Some(engine::freeze)),
        (&two, Some(engine::discard)),
        (&one, Some(engine::rollback)),
        (&committing, None),
    ] {
        for first in cuts(start, command.map(|c| (c, true))) {
            let original = from_original(first);
            for command in [engine::repair as Command, engine::discard, engine::rollback] {
                for second in cuts_in(&original, |sim| drop(command(sim, false))) {
                    settle(second, "after a command in the original Windows");
                }
            }
        }
    }
}

/// The session is gone, and that is why the owner repairs.
#[test]
fn repair_without_the_session() {
    let mut sim = updating(updated(Sim::new(), 1), 2);
    assert!(sim.command(engine::freeze, false));
    let mut sim = from_original(sim);
    sim.lose_session(sim.state.fresh);
    let both = frozen(&[1, 2]);
    for mut cut in cuts_in(&sim, |sim| drop(engine::repair(sim, false))) {
        if cut.starts_original() || matches!(cut.state.mode, Mode::Commit(_)) {
            cut = from_original(cut);
            assert!(cut.command(engine::repair, false));
        }
        assert_eq!(settle(cut, "after the repair"), both);
    }
    assert!(sim.command(engine::repair, false));
    assert_eq!(settle(sim, "after the repair"), both);
}

/// The sweeps use snapshots, which must be what a real cut leaves.
#[test]
fn snapshots_are_what_a_cut_leaves() {
    let start = updating(updated(Sim::new(), 1), 2);
    let command = Some((engine::freeze as Command, true));
    let snapshots = cuts(&start, command);
    for (cut, snapshot) in snapshots.iter().enumerate() {
        let mut sim = start.clone();
        sim.fuse = Some(cut);
        let finished = timeline(&mut sim, command).is_some();
        assert_eq!(finished, cut + 1 == snapshots.len());
        assert_eq!(sim.fingerprint(), snapshot.fingerprint(), "cut {cut}");
    }
}

#[test]
fn windows_update_changes_the_default_or_the_menu() {
    let one = updated(Sim::new(), 1);
    let two = updating(one.clone(), 2);
    for (start, command, rest) in [
        (&one, engine::thaw as Command, thawed(&[1])),
        (&two, engine::freeze, frozen(&[1, 2])),
        (&two, engine::discard, frozen(&[1])),
    ] {
        let mut done = start.clone().with_menu(!0);
        assert_eq!(run(&mut done, command), rest);
        for sim in done.changed_by_windows() {
            for cut in cuts(&sim, None) {
                // Any start that Rewind gets to finish puts the boot store right.
                let ours = cut.changed_by_windows().remove(0);
                assert_eq!(settle(ours, "after Windows Update"), rest);
            }
        }
    }
}

#[test]
#[ignore = "takes long, for before a release"]
fn full_sweep() {
    sim::full_sweep();
}

/// Making the small template takes minutes. Somebody switches the PC off, again and again.
#[test]
fn power_off_while_the_small_template_is_made() {
    let mut start = updating(updated(Sim::new(), 1), 2);
    assert!(start.command(engine::freeze, false));
    for mut sim in [start.clone(), start.with_menu(!0)] {
        for _ in 0..5 {
            for cut in cuts_in(&sim, |sim| drop(sim.start())) {
                if cut.has_templates(2) == (true, false) {
                    sim = cut;
                    break;
                }
            }
            assert_eq!(sim.has_templates(2), (true, false));
            assert!(matches!(sim.state.mode, Mode::Commit(2)));
            let status = engine::status(Some(&sim.state), sim.booted, sim.service);
            assert_eq!(status.protection, Protection::Finishing);
        }
        assert_eq!(settle(sim, "after five times"), frozen(&[1, 2]));
    }
}

/// These look like a finished start, because the state and the used mark are the same.
#[test]
fn frozen_is_not_shown_too_early() {
    let shown = |sim: &Sim, service| engine::protection(&sim.state, sim.booted, service).0;

    // After a freeze the PC restarts once more, into the Windows with the changes.
    let mut sim = updating(Sim::new(), 1);
    assert!(sim.command(engine::freeze, false));
    sim.start_from_menu(BootTarget::Session(sim.state.fresh));
    assert_eq!(shown(&sim, Service::Working), Protection::Finishing);
    assert!(engine::on_boot(&mut sim).unwrap().will_restart);
    assert_eq!(shown(&sim, Service::Restarting), Protection::Finishing);

    // The power went before the default changed, so the used session starts again. The service
    // cannot replace the other one yet, and tries again for a minute.
    let mut sim = Sim::new();
    let Booted::Session(running) = sim.booted else {
        panic!("not frozen")
    };
    assert_ne!(sim.state.fresh, running);
    sim.start_from_menu(BootTarget::Session(running));
    sim.refresh_fails = true;
    assert!(engine::on_boot(&mut sim).is_err());
    assert_eq!(shown(&sim, Service::Working), Protection::Problem);
}

/// With a cut everywhere in `rewind menu` and in the start after it, whatever is chosen there.
fn menu_everywhere(start: &Sim, rest: &Rest) {
    let after_menu = |sim: &Sim| {
        let mut original = sim.clone();
        original.start_from_menu(BootTarget::Original);
        [sim.clone(), original]
    };
    let next = start.menu_starts().unwrap();
    let states = cuts_in(start, |sim| sim.restart_into_menu().unwrap());
    assert_eq!(states.last().unwrap().next_without_a_choice(), (true, next));
    for first in distinct(states) {
        for next in after_menu(&first) {
            for second in distinct(cuts(&next, None)) {
                assert_eq!(settle_once(&second, "after the menu"), *rest);
                Sweep::other_starts(&second, rest, "after the menu");
            }
        }
    }
}

#[test]
fn the_menu_on_request() {
    let one = updated(Sim::new(), 1);
    let mut thawing = one.clone();
    assert!(thawing.command(engine::thaw, false));
    for (start, rest) in [
        (Sim::new(), frozen(&[])),
        (one.clone(), frozen(&[1])),
        (updated(one.clone(), 2), frozen(&[1, 2])),
        (updating(Sim::new(), 1), thawed(&[1])),
        (updating(one, 2), thawed(&[1, 2])),
        (thawing, thawed(&[1])),
    ] {
        for plug_pulled in [false, true] {
            let mut start = start.clone().with_menu(!0);
            start.plug_pulled = plug_pulled;
            let next = start.menu_starts().unwrap();
            assert_eq!(start.next_without_a_choice(), (false, next));
            let states = cuts_in(&start, |sim| sim.restart_into_menu().unwrap());
            for sim in &states {
                assert_eq!(sim.next_without_a_choice().1, next);
                assert_eq!(sim.state, start.state);
            }
            menu_everywhere(&start, &rest);
        }
    }
}

#[test]
fn the_menu_is_refused_when_it_would_not_be_safe() {
    let two = updating(updated(Sim::new(), 1), 2);
    let mut committing = two.clone();
    assert!(committing.command(engine::freeze, false));
    let mut dropped = two.clone();
    assert!(dropped.command(engine::discard, false));
    let mut back = updated(Sim::new(), 1);
    assert!(back.command(engine::rollback, false));
    for sim in [committing, dropped, back, from_original(two)] {
        assert_eq!(sim.menu_starts(), None);
    }
}

/// The lock is free again when the boot rules stop with an error, also between two tries.
#[test]
fn the_menu_after_the_service_failed() {
    let one = updated(Sim::new(), 1);
    let two = updating(one.clone(), 2);
    for (start, command) in [
        (&one, None),
        (&two, None),
        (&one, Some(engine::thaw as Command)),
        (&two, Some(engine::freeze)),
        (&two, Some(engine::discard)),
        (&one, Some(engine::rollback)),
    ] {
        for (plug_pulled, restart) in [(false, true), (true, true), (true, false)] {
            let mut start = start.clone().with_menu(!0);
            start.plug_pulled = plug_pulled;
            for cut in distinct(cuts(&start, command.map(|c| (c, restart)))) {
                let failed = cut.service_failed();
                if failed.menu_starts().is_some() {
                    menu_everywhere(&failed, &settle_once(&cut, "without the menu"));
                }
            }
        }
    }
}

/// "Freeze PC" has answered, and then the power goes before Windows has closed the layer.
fn cut_after_the_answer(start: &Sim) -> Sim {
    let mut sim = start.clone();
    assert!(sim.command(engine::freeze, false));
    sim.pull_the_plug();
    sim
}

/// Every start until the PC comes to rest.
fn starts(sim: &mut Sim) -> Vec<Booted> {
    sim.started.clear();
    sim.start().unwrap();
    sim.started.clone()
}

#[test]
fn a_layer_that_was_not_closed_is_started_once_more() {
    let two = updating(updated(Sim::new(), 1), 2);
    let layer = Booted::Layer(2);
    for start in [two.clone(), two.with_menu(!0)] {
        let mut normal = start.clone();
        assert!(normal.command(engine::freeze, true));
        let s = normal.state.fresh;
        let [first, last] = [Booted::Session(s), Booted::Session(s.other())];
        assert_eq!(starts(&mut normal), [first, last]);

        // Windows can say for ever that the layer was not closed. That ends after three tries.
        let without_end = [first, layer, first, layer, first, layer, first, last];
        let cut = cut_after_the_answer(&start);
        for (answer, expected, large) in [
            (Answer::Right, &[first, layer, first, last][..], false),
            (Answer::No, &without_end, false),
            (Answer::Yes, &[first, last], true),
            (Answer::Error, &[first, last], true),
        ] {
            let mut sim = cut.clone();
            sim.closed_cleanly = answer;
            assert_eq!(starts(&mut sim), expected, "{answer:?}");
            assert_eq!(sim.locked_large.contains(&2), large, "{answer:?}");
            assert_eq!((sim.state.close_tries, sim.state.used_boots), (0, 0));
            assert_eq!(settle(sim, "after the freeze"), frozen(&[1, 2]));
        }
        let mut wrong = start.clone();
        wrong.closed_cleanly = Answer::No;
        assert!(wrong.command(engine::freeze, true));
        assert_eq!(starts(&mut wrong), without_end);
        // Once: later starts do not ask again.
        assert_eq!(starts(&mut wrong), [first]);
        assert_eq!(starts(&mut wrong), [last]);
    }
}

/// A session runs the version of the layer before, and somebody can also install an older one.
#[test]
fn versions_that_do_not_count_the_tries() {
    let two = updating(updated(Sim::new(), 1), 2);
    for (old_sessions, old_layers) in [(true, false), (false, true), (true, true)] {
        let mut start = two.clone();
        (start.old_sessions, start.old_layers) = (old_sessions, old_layers);
        let cut = cut_after_the_answer(&start);
        for answer in [Answer::Right, Answer::No] {
            let mut sim = cut.clone();
            sim.closed_cleanly = answer;
            // One try, as without the counter.
            assert_eq!(starts(&mut sim.clone()).len(), 4, "{answer:?}");
            cut_everywhere(sim, None, frozen(&[1, 2]), frozen(&[1, 2]));
        }
    }
}

#[test]
fn state_files_of_other_versions() {
    let mut state = State::installed();
    state.close_tries = 2;
    let mut file = serde_json::to_value(&state).unwrap();
    // A newer version can have more fields.
    file["not_known_yet"] = 1.into();
    assert_eq!(
        serde_json::from_value::<State>(file.clone()).unwrap(),
        state
    );
    file.as_object_mut().unwrap().remove("close_tries").unwrap();
    state.close_tries = 0;
    assert_eq!(serde_json::from_value::<State>(file).unwrap(), state);
}

#[test]
fn cuts_while_the_layer_is_started_once_more() {
    let frozen_pc = frozen(&[1, 2]);
    let cut = cut_after_the_answer(&updating(updated(Sim::new(), 1), 2));
    for answer in [Answer::Right, Answer::No, Answer::Yes, Answer::Error] {
        let mut sim = cut.clone();
        sim.closed_cleanly = answer;
        cut_everywhere(sim, None, frozen_pc.clone(), frozen_pc.clone());
    }
    // The layer cannot be locked in after all.
    for answer in [Answer::Right, Answer::No] {
        let mut sim = cut.clone();
        (sim.closed_cleanly, sim.cannot_lock) = (answer, true);
        cut_everywhere(sim, None, thawed(&[1, 2]), thawed(&[1, 2]));
    }
}

/// Every PC that is still locking in the layer after 0, 1, 2... more cuts.
fn cut_again(start: Sim, times: usize) -> Vec<Vec<Sim>> {
    let mut all = vec![vec![start]];
    for _ in 0..times {
        let next = all.last().unwrap().iter();
        let next = next.flat_map(|sim| cuts_in(sim, |s| drop(s.start())));
        let locking = |sim: &Sim| matches!(sim.state.mode, Mode::Commit(_));
        let next = distinct(next.filter(locking).collect());
        assert!(!next.is_empty());
        all.push(next);
    }
    all
}

/// `start` panics when Rewind gives up, or when there is no room.
#[test]
fn many_cuts_while_the_layer_is_started_once_more() {
    let start = cut_after_the_answer(&updating(updated(Sim::new(), 1), 2));
    for start in [start.clone(), start.with_menu(!0)] {
        let mut large = vec![];
        for sims in cut_again(start, 5) {
            large.push(0);
            for sim in sims {
                let mut done = sim.clone();
                assert!(starts(&mut done).len() <= 8);
                *large.last_mut().unwrap() += done.locked_large.len();
                assert_eq!(settle_once(&sim, "after many cuts"), frozen(&[1, 2]));
            }
        }
        // Three tries, so it takes three more cuts.
        assert_eq!(large[..3], [0; 3]);
        assert!(large[3] > 0);
    }
}

/// Nothing says THAWED or FROZEN in these starts, and the owner cannot change anything.
#[test]
fn commands_while_the_layer_is_started_once_more() {
    let start = cut_after_the_answer(&updating(updated(Sim::new(), 1), 2)).with_menu(!0);
    let both = frozen(&[1, 2]);
    let mut seen = vec![];
    for cut in cut_again(start, 5).into_iter().flatten() {
        // Somebody goes into the original Windows, and repairs or drops the changes there.
        let original = from_original(cut.clone());
        for (command, rest) in [
            (engine::repair as Command, &both),
            (engine::discard, &frozen(&[1])),
        ] {
            let states = cuts_in(&original, |sim| assert!(sim.command(command, false)));
            let done = states.last().unwrap();
            assert_eq!(settle_once(done, "after the command"), *rest);
            for sim in distinct(states) {
                let now = settle_once(&sim, "during the command");
                assert!(now == *rest || now == both, "{now:?}");
            }
        }
        let mut refused = original;
        refused.ops = 0;
        assert!(!engine::rollback(&mut refused, true).unwrap().ok);
        assert_eq!(refused.ops, 0);

        let running = cut.service_failed();
        if running.booted == Booted::Layer(2) && running.state.close_tries == 0 {
            // Still the Windows in which the freeze was ordered.
            continue;
        }
        seen.push((running.booted, running.state.close_tries));
        for service in [Service::Working, Service::Restarting] {
            let shown = engine::protection(&running.state, running.booted, service);
            assert_eq!(shown, (Protection::Finishing, None));
        }
        assert_eq!(running.menu_starts(), None);
        for command in [
            engine::thaw as Command,
            engine::freeze,
            engine::discard,
            engine::rollback,
            engine::repair,
        ] {
            let mut sim = running.clone();
            sim.ops = 0;
            assert!(!command(&mut sim, true).unwrap().ok);
            assert_eq!(sim.ops, 0);
        }
        // The service tries again, in the same Windows.
        let mut again = running;
        engine::on_boot(&mut again).unwrap();
        assert_eq!(settle_once(&again, "tried again"), both);
    }
    for tries in 1..=3 {
        assert!(seen.contains(&(Booted::Layer(2), tries)), "{tries}");
    }
}

#[test]
fn two_cuts_during_a_freeze_leave_no_large_layer() {
    let two = updating(updated(Sim::new(), 1), 2);
    let check = |sim: &Sim| {
        let mut sim = sim.clone();
        sim.start().unwrap();
        sim.start().unwrap();
        assert!(sim.locked_large.is_empty());
    };
    for start in [two.clone(), two.with_menu(!0)] {
        for restart in [true, false] {
            let states = cuts(&start, Some((engine::freeze, restart)));
            assert!(states.iter().any(|sim| sim.full_disks() > 0));
            for first in distinct(states) {
                check(&first);
                let again = cuts_in(&first, |sim| drop(sim.start()));
                distinct(again).iter().for_each(check);
            }
        }
    }
}
