//! Folders on C: that are always thawed, through power cuts.

mod sim;

use rewind_core::engine;
use rewind_core::platform::Platform;
use rewind_core::status::{DriveMode, Outcome, Protection, Service, Status};
use rewind_core::types::{BootTarget, PlaceId, Stage};
use sim::{Command, Content, Rest, STRAY, Sim, cut_everywhere, timeline};

const GAMES: &str = r"C:\Games";

/// Does the long work at once, and only then restarts.
fn worked(p: &mut dyn Platform, ordered: Outcome, restart: bool) -> anyhow::Result<Outcome> {
    if !ordered.ok || ordered.will_restart {
        return Ok(ordered);
    }
    let mut done = engine::finish_work(p)?;
    if done.ok && restart {
        p.reboot()?;
        done.will_restart = true;
    }
    Ok(done)
}

const ADD: Command = |p, r| {
    let ordered = engine::add_folder(p, GAMES, DriveMode::AlwaysThawed, r)?;
    worked(p, ordered, r)
};
/// For the folder on the list, or number 99 if there is none.
const REMOVE: Command = |p, r| {
    let id = listed(p)?;
    let ordered = engine::remove_folder(p, id, r)?;
    worked(p, ordered, r)
};
/// For the oldest old copy that is not needed, or else the oldest one.
const DELETE: Command = |p, r| {
    let copies = look(p)?.old_copies;
    let copy = copies.iter().find(|c| !c.needed).or(copies.first());
    let ordered = engine::delete_copy(p, copy.map_or(99, |c| c.id))?;
    worked(p, ordered, r)
};

fn listed(p: &dyn Platform) -> anyhow::Result<PlaceId> {
    Ok(look(p)?.folders.first().map_or(99, |f| f.id))
}

fn look(p: &dyn Platform) -> anyhow::Result<Status> {
    let (state, booted) = (p.load_state()?, p.booted()?);
    let mut status = engine::status(Some(&state), booted, Service::Done);
    let mut places = vec![];
    for place in &state.places {
        places.push((place.id, p.place_facts(place)?));
    }
    let setup = p.setup_folders()?.unwrap_or_default();
    engine::fill_places(&mut status, Some(&state), &[], &places, &setup);
    Ok(status)
}

fn status(sim: &Sim) -> Status {
    look(sim).unwrap()
}

fn set(content: &[u32]) -> Content {
    content.iter().copied().collect()
}

/// `kept` is whether changes in the folder are kept.
fn rest(thawed: bool, windows: &[u32], kept: bool, games: &[u32]) -> Rest {
    Rest {
        thawed,
        content: set(windows),
        places: [(GAMES.to_string(), (kept, set(games)))].into(),
    }
}

fn run(sim: &mut Sim, command: Command) -> Rest {
    assert!(sim.command(command, true) && sim.restarting());
    sim.start().unwrap()
}

fn refused(sim: &Sim, command: Command) -> String {
    let mut sim = sim.clone();
    sim.ops = 0;
    let outcome = command(&mut sim, true).unwrap();
    assert!(!outcome.ok && !outcome.will_restart, "{}", outcome.message);
    assert_eq!(sim.ops, 0, "{}", outcome.message);
    outcome.message
}

fn copies(sim: &Sim) -> Vec<(PlaceId, Content)> {
    let all = sim.copies.iter();
    all.map(|(id, (content, _))| (*id, content.clone()))
        .collect()
}

/// The folder holds 10.
fn thawed() -> Sim {
    let mut sim = Sim::with(&[GAMES]);
    run(&mut sim, engine::thaw);
    sim
}

/// Thawed, with the link and a new file 11 in the copy.
fn added() -> Sim {
    let mut sim = thawed();
    run(&mut sim, ADD);
    sim.write(GAMES, 11);
    sim
}

/// Frozen with update 1, the link, and 12 added by a customer.
fn in_use() -> Sim {
    let mut sim = added();
    sim.install(1);
    assert_eq!(
        run(&mut sim, engine::freeze),
        rest(false, &[1], true, &[10, 11])
    );
    sim.write(GAMES, 12);
    sim
}

#[test]
fn adding_a_folder() {
    refused(&Sim::with(&[GAMES]), ADD);
    let mut sim = thawed();
    let same = rest(true, &[], true, &[10]);
    cut_everywhere(sim.clone(), Some(ADD), same.clone(), same.clone());

    // Files saved while it is copied are not lost.
    assert!(sim.command(ADD, false));
    sim.write(GAMES, 11);
    let more = rest(true, &[], true, &[10, 11]);
    cut_everywhere(sim.clone(), None, more.clone(), more.clone());
    sim.start().unwrap();
    assert_eq!(copies(&sim), [(0, set(&[10, 11]))]);
    let folder = &status(&sim).folders[0];
    assert_eq!((folder.path.as_str(), folder.size_gb), (GAMES, Some(1)));
    assert_eq!(
        (folder.mode, folder.next_mode),
        (DriveMode::AlwaysThawed, DriveMode::AlwaysThawed)
    );
    assert!(folder.prepared && folder.note.is_none() && !folder.follows_drive);
    assert!(refused(&sim, ADD).contains("on the list already"));

    let kept = rest(false, &[], true, &[10, 11]);
    cut_everywhere(sim.clone(), Some(engine::freeze), more, kept);
    run(&mut sim, engine::freeze);
    sim.write(GAMES, 12);
    assert_eq!(sim.start(), Some(rest(false, &[], true, &[10, 11, 12])));
    assert_eq!(status(&sim).protection, Protection::Frozen);
}

/// The owner adds a folder and does not restart, or not even waits for the copy.
#[test]
fn a_move_that_nobody_finished() {
    let mut copied = thawed();
    assert!(copied.command(ADD, false));
    let mut copying = thawed();
    assert!(
        engine::add_folder(&mut copying, GAMES, DriveMode::AlwaysThawed, false)
            .unwrap()
            .ok
    );
    for (sim, next) in [
        (copied, DriveMode::AlwaysThawed),
        (copying, DriveMode::Frozen),
    ] {
        let seen = status(&sim);
        assert_eq!(seen.protection, Protection::Thawed);
        let folder = &seen.folders[0];
        assert_eq!((folder.mode, folder.next_mode), (DriveMode::Frozen, next));
        assert!(!folder.prepared);
        assert!(folder.note.as_ref().unwrap().contains("not Always THAWED"));
        let reason = refused(&sim, engine::freeze);
        // The window looks for these words.
        assert!(reason.contains(GAMES) && reason.contains("restart the PC"));

        let before = rest(true, &[], true, &[10]);
        let after = rest(false, &[], false, &[10]);
        cut_everywhere(
            sim.clone(),
            Some(engine::discard),
            before.clone(),
            after.clone(),
        );
        let mut original = sim.clone();
        original.start_from_menu(BootTarget::Original);
        cut_everywhere(
            original,
            Some(engine::discard),
            before.clone(),
            after.clone(),
        );

        let mut elsewhere = sim.clone();
        elsewhere.start_from_menu(BootTarget::Original);
        assert!(engine::next_work(&elsewhere).unwrap().is_none());
        let mut dropping = sim.clone();
        assert!(dropping.command(engine::discard, false));
        assert!(engine::next_work(&dropping).unwrap().is_none());

        let mut dropped = sim.clone();
        assert_eq!(run(&mut dropped, engine::discard), after);
        assert!(dropped.state.places.is_empty() && copies(&dropped).is_empty());
        assert!(status(&dropped).folders.is_empty());

        // Taking it off the list again needs no restart.
        cut_everywhere(sim.clone(), Some(REMOVE), before.clone(), before);
        let mut cancelled = sim;
        assert!(cancelled.command(REMOVE, false));
        assert!(cancelled.state.places.is_empty() && copies(&cancelled).is_empty());
        assert_eq!(run(&mut cancelled, engine::freeze), after);
    }
}

#[test]
fn dropping_the_changes_after_a_move() {
    let sim = added();
    let before = rest(true, &[], true, &[10, 11]);
    let after = rest(false, &[], false, &[10]);
    cut_everywhere(sim.clone(), Some(engine::discard), before, after.clone());

    let mut sim = sim;
    assert_eq!(run(&mut sim, engine::discard), after);
    assert!(status(&sim).folders.is_empty());
    let old = &status(&sim).old_copies;
    assert_eq!(
        (old.len(), old[0].path.as_str(), old[0].needed),
        (1, GAMES, false)
    );
    assert_eq!(copies(&sim), [(0, set(&[10, 11]))]);

    // The next thaw gets the same layer number, and must not find the old copy.
    run(&mut sim, engine::thaw);
    assert!(status(&sim).folders.is_empty());
    assert_eq!(run(&mut sim, ADD), rest(true, &[], true, &[10]));
    assert_eq!(copies(&sim), [(0, set(&[10, 11])), (1, set(&[10]))]);

    let same = rest(true, &[], true, &[10]);
    cut_everywhere(sim.clone(), Some(DELETE), same.clone(), same);
    assert!(sim.command(DELETE, false));
    assert_eq!(copies(&sim), [(1, set(&[10]))]);
    assert!(refused(&sim, DELETE).contains("not on the list"));
    let current = |p: &mut dyn Platform, _| engine::delete_copy(p, 1);
    assert!(refused(&sim, current).contains("not on the list"));
}

#[test]
fn undoing_the_update_with_the_move() {
    let sim = in_use();
    let before = rest(false, &[1], true, &[10, 11, 12]);
    let after = rest(false, &[], false, &[10]);
    cut_everywhere(
        sim.clone(),
        Some(engine::rollback),
        before.clone(),
        after.clone(),
    );
    let mut original = sim.clone();
    original.start_from_menu(BootTarget::Original);
    cut_everywhere(original, Some(engine::rollback), before, after.clone());

    let mut sim = sim;
    assert!(sim.command(engine::rollback, false));
    assert!(
        status(&sim).old_copies[0].needed,
        "the running Windows still shows it"
    );
    refused(&sim, DELETE);
    assert_eq!(sim.start(), Some(after));
    assert_eq!(copies(&sim), [(0, set(&[10, 11, 12]))]);
    assert!(!status(&sim).old_copies[0].needed);
    assert!(sim.command(DELETE, false));
    assert!(copies(&sim).is_empty() && sim.state.places.is_empty());
}

#[test]
fn removing_a_folder() {
    let mut sim = in_use();
    refused(&sim, REMOVE);
    run(&mut sim, engine::thaw);
    let same = rest(true, &[1], true, &[10, 11, 12]);
    cut_everywhere(sim.clone(), Some(REMOVE), same.clone(), same.clone());

    assert!(sim.command(REMOVE, false));
    assert!(status(&sim).folders[0].cannot_change.is_some());
    assert!(refused(&sim, engine::freeze).contains(GAMES));
    let back = rest(false, &[1], true, &[10, 11, 12]);
    cut_everywhere(sim.clone(), Some(engine::discard), same, back.clone());

    sim.write(GAMES, 13);
    let more = rest(true, &[1], true, &[10, 11, 12, 13]);
    assert_eq!(sim.start(), Some(more.clone()));
    // From here on it is an ordinary folder, and the copy is the version before.
    sim.write(GAMES, 14);
    assert_eq!(copies(&sim), [(0, set(&[10, 11, 12, 13]))]);
    assert!(status(&sim).folders.is_empty() && status(&sim).old_copies[0].needed);
    assert!(refused(&sim, DELETE).contains("Undo last update"));

    let before = rest(true, &[1], true, &[10, 11, 12, 13, 14]);
    let after = rest(false, &[1], false, &[10, 11, 12, 13, 14]);
    cut_everywhere(
        sim.clone(),
        Some(engine::freeze),
        before.clone(),
        after.clone(),
    );
    let linked = rest(false, &[1], true, &[10, 11, 12, 13]);
    cut_everywhere(sim.clone(), Some(engine::discard), before, linked.clone());

    run(&mut sim, engine::freeze);
    assert!(refused(&sim, DELETE).contains("Undo last update"));
    cut_everywhere(sim.clone(), Some(engine::rollback), after, linked);
    run(&mut sim, engine::rollback);
    assert!(status(&sim).old_copies.is_empty());
    assert_eq!(status(&sim).folders.len(), 1);
}

#[test]
fn adding_and_removing_in_one_thaw() {
    let mut sim = added();
    assert_eq!(run(&mut sim, REMOVE), rest(true, &[], true, &[10, 11]));
    assert!(!status(&sim).old_copies[0].needed);
    run(&mut sim, ADD);
    sim.write(GAMES, 12);
    assert_eq!(copies(&sim), [(0, set(&[10, 11])), (1, set(&[10, 11, 12]))]);
    run(&mut sim, engine::freeze);
    assert!(sim.command(DELETE, false));
    assert_eq!(sim.start(), Some(rest(false, &[], true, &[10, 11, 12])));
}

#[test]
fn files_in_use_at_the_switch() {
    let mut sim = thawed();
    assert!(sim.command(ADD, false));
    sim.c_in_use = true;
    sim.expected_problems = vec![GAMES.into()];
    for _ in 0..3 {
        assert_eq!(sim.start(), Some(rest(true, &[], true, &[10])));
        refused(&sim, engine::freeze);
    }
    let mut cancelled = sim.clone();
    assert!(cancelled.command(REMOVE, false));
    assert!(copies(&cancelled).is_empty());
    sim.c_in_use = false;
    sim.expected_problems.clear();
    sim.start().unwrap();
    assert!(status(&sim).folders[0].prepared);

    assert!(sim.command(REMOVE, false));
    sim.c_in_use = true;
    sim.expected_problems = vec![GAMES.into()];
    assert_eq!(sim.start(), Some(rest(true, &[], true, &[10])));
    assert!(refused(&sim, engine::freeze).contains(GAMES));
    sim.c_in_use = false;
    sim.expected_problems.clear();
    sim.start().unwrap();
    assert!(status(&sim).folders.is_empty());
}

/// The folder and the link cannot be swapped in one step. A program that starts before the service
/// can make a new folder in the gap.
#[test]
fn a_new_folder_in_the_gap() {
    for early_program in [false, true] {
        let mut sim = thawed();
        sim.early_program = early_program;
        let same = rest(true, &[], true, &[10]);
        for command in [ADD, REMOVE] {
            assert!(sim.command(command, false));
            cut_everywhere(sim.clone(), None, same.clone(), same.clone());
            let mut in_the_gap = 0;
            for cut in 0.. {
                let mut sim = sim.clone();
                sim.fuse = Some(cut);
                let finished = sim.start().is_some();
                sim.fuse = None;
                assert_eq!(sim.start(), Some(same.clone()));
                assert!(sim.strays.iter().all(|s| *s == set(&[STRAY])));
                in_the_gap += sim.strays.len();
                if finished {
                    break;
                }
            }
            assert_eq!(in_the_gap, usize::from(early_program));
            sim.start().unwrap();
        }
    }
}

#[test]
fn a_folder_that_cannot_be_put_back() {
    let mut sim = thawed();
    for command in [ADD, REMOVE] {
        assert!(sim.command(command, false));
        sim.c_undo_fails = true;
        sim.expected_problems = vec![GAMES.into()];
        for _ in 0..3 {
            assert_eq!(sim.start().unwrap().places, Default::default());
            let seen = status(&sim);
            assert_eq!(seen.protection, Protection::Problem);
            assert!(seen.problem.unwrap().contains(GAMES));
            // Nothing may go on from here except the next start.
            refused(&sim, engine::freeze);
            assert!(engine::next_work(&sim).unwrap().is_none());
            let mut still = sim.clone();
            REMOVE(&mut still, false).unwrap();
            assert_eq!(still.state, sim.state);
            assert_eq!(copies(&still), [(0, set(&[10]))]);
        }
        let mut dropped = sim.clone();
        dropped.expected_problems.clear();
        let after = rest(false, &[], false, &[10]);
        assert_eq!(run(&mut dropped, engine::discard), after);

        sim.c_undo_fails = false;
        sim.expected_problems.clear();
        assert_eq!(sim.start(), Some(rest(true, &[], true, &[10])));
    }
}

/// A move can only be finished by the Windows that is thawed now and at the next start.
#[test]
fn moves_need_the_thawed_windows() {
    let mut freezing = thawed();
    assert!(freezing.command(engine::freeze, false));
    refused(&freezing, ADD);
    let mut sim = added();
    let mut elsewhere = sim.clone();
    elsewhere.start_from_menu(BootTarget::Original);
    refused(&elsewhere, REMOVE);
    refused(&elsewhere, ADD);
    assert!(sim.command(engine::freeze, false));
    refused(&sim, REMOVE);
}

#[test]
fn problems_with_a_linked_folder() {
    let mut sim = in_use();
    refused(&sim, |p, _| engine::clean_folder(p, 0));
    // The folder stays when Windows cannot prepare the next session.
    let mut failing = sim.clone();
    failing.refresh_fails = true;
    failing.start_from_menu(BootTarget::Session(sim.state.fresh));
    assert!(engine::on_boot(&mut failing).is_err());
    assert_eq!(status(&failing).folders.len(), 1);

    sim.copies.clear();
    let seen = status(&sim);
    assert_eq!(seen.protection, Protection::Problem);
    assert!(seen.problem.unwrap().contains(GAMES));
}

#[test]
fn failed_copies() {
    let mut sim = thawed();
    sim.c_unreadable = true;
    let outcome = ADD(&mut sim, true).unwrap();
    assert!(
        !outcome.ok && outcome.message.contains("encrypted"),
        "{}",
        outcome.message
    );
    assert_eq!(status(&sim).protection, Protection::Problem);
    assert!(refused(&sim, engine::freeze).contains("encrypted"));
    let mut cancelled = sim.clone();
    assert!(cancelled.command(REMOVE, false));
    assert_eq!(status(&cancelled).protection, Protection::Thawed);

    sim.c_unreadable = false;
    let id = listed(&sim).unwrap();
    assert!(
        engine::set_folder(&mut sim, id, DriveMode::AlwaysThawed, false)
            .unwrap()
            .ok
    );
    engine::finish_work(&mut sim).unwrap();
    sim.start().unwrap();
    assert!(status(&sim).folders[0].prepared);

    sim.c_unreadable = true;
    let outcome = REMOVE(&mut sim, true).unwrap();
    assert!(
        !outcome.ok && outcome.message.contains("full"),
        "{}",
        outcome.message
    );
    assert!(refused(&sim, engine::freeze).contains("full"));
    assert!(
        status(&sim).folders[0].cannot_change.is_none(),
        "it can be tried again"
    );
    let keep: Command = |p, r| {
        let id = listed(p)?;
        engine::set_folder(p, id, DriveMode::AlwaysThawed, r)
    };
    let mut kept = sim.clone();
    assert!(kept.command(keep, false));
    assert_eq!(status(&kept).protection, Protection::Thawed);
    assert_eq!(
        run(&mut kept, engine::freeze),
        rest(false, &[], true, &[10])
    );
    // The settled state must have no half copy left in the layer.
    let same = rest(false, &[], true, &[10]);
    cut_everywhere(kept, None, same.clone(), same);

    sim.c_unreadable = false;
    run(&mut sim, REMOVE);
    assert!(status(&sim).folders.is_empty());

    // An old copy that cannot be deleted stays on the list.
    sim.c_in_use = true;
    assert!(!DELETE(&mut sim, false).unwrap().ok);
    assert_eq!(status(&sim).old_copies.len(), 1);
    sim.c_in_use = false;
    assert!(sim.command(DELETE, false));
    assert!(copies(&sim).is_empty());
}

/// Whether the link was made is not known after a power cut, so the copy must stay.
#[test]
fn a_copy_that_may_have_been_shown_is_not_deleted() {
    let mut start = thawed();
    assert!(start.command(ADD, false));
    let mut moved = 0;
    for cut in 0.. {
        let mut sim = start.clone();
        sim.fuse = Some(cut);
        if sim.start().is_some() {
            break;
        }
        sim.fuse = None;
        let moving = sim.state.places[0].stage == Stage::Moved;
        sim.start_from_menu(BootTarget::Original);
        assert_eq!(
            run(&mut sim, engine::discard),
            rest(false, &[], false, &[10])
        );
        assert_eq!(
            status(&sim).old_copies.len(),
            usize::from(moving),
            "cut {cut}"
        );
        moved += usize::from(moving);
    }
    assert!(moved > 2, "{moved}");
}

#[test]
fn a_folder_from_setup() {
    let mut sim = Sim::with_setup_folder(GAMES);
    assert_eq!(sim.start(), Some(rest(false, &[], true, &[50])));
    let folder = &status(&sim).folders[0];
    assert_eq!(
        (folder.path.as_str(), folder.mode),
        (GAMES, DriveMode::AlwaysThawed)
    );
    refused(&sim, REMOVE);
    run(&mut sim, engine::thaw);
    refused(&sim, ADD);
    refused(&sim, |p, r| {
        engine::add_folder(p, r"C:\Games\One", DriveMode::AlwaysThawed, r)
    });
    refused(&sim, |p, r| {
        let id = listed(p)?;
        engine::set_folder(p, id, DriveMode::Frozen, r)
    });
    let mut older_build = sim.clone();
    older_build.c_is_fixed = true;
    let first = |p: &mut dyn Platform, r| engine::remove_folder(p, PlaceId::MAX, r);
    let only_in_setup = "This can be changed only during setup in this version.";
    assert_eq!(refused(&older_build, first), only_in_setup);
    let same = rest(true, &[], true, &[50]);
    cut_everywhere(sim.clone(), Some(REMOVE), same.clone(), same);

    run(&mut sim, REMOVE);
    sim.write(GAMES, 51);
    let seen = status(&sim);
    assert!(seen.folders.is_empty() && seen.old_copies.is_empty());
    refused(&sim, |p, _| engine::delete_copy(p, 0));
    let mut dropped = sim.clone();
    assert_eq!(
        run(&mut dropped, engine::discard),
        rest(false, &[], true, &[50])
    );
    assert_eq!(status(&dropped).folders.len(), 1);

    // Added again, it gets a copy of its own. The original Windows keeps what it had.
    run(&mut sim, ADD);
    sim.write(GAMES, 52);
    run(&mut sim, engine::freeze);
    assert_eq!(
        copies(&sim),
        [(1, set(&[50, 51, 52])), (PlaceId::MAX, set(&[50]))]
    );
    run(&mut sim, engine::rollback);
    assert_eq!(sim.start(), Some(rest(false, &[], true, &[50])));
}

#[test]
fn uninstall_keeps_every_copy() {
    let keep: Command = |p, _| engine::keep_copies(p);
    // An old copy, one in use, and one that is only half there.
    let mut sim = added();
    run(&mut sim, REMOVE);
    run(&mut sim, ADD);
    sim.write(GAMES, 12);
    let mut half = thawed();
    half.fuse = Some(1);
    assert!(!half.command(ADD, false));
    half.fuse = None;
    refused(&sim, keep);
    for (mut sim, kept) in [
        (sim, vec![set(&[10, 11]), set(&[10, 11, 12])]),
        (half, vec![]),
    ] {
        sim.start_from_menu(BootTarget::Original);
        for cut in 0.. {
            let mut sim = sim.clone();
            sim.fuse = Some(cut);
            let finished = sim.command(keep, false);
            sim.fuse = None;
            sim.start_from_menu(BootTarget::Original);
            let outcome = keep(&mut sim, false).unwrap();
            assert_eq!(
                sim.kept.values().cloned().collect::<Vec<_>>(),
                kept,
                "cut {cut}"
            );
            assert!(sim.copies.is_empty());
            assert_eq!(
                outcome.message.matches("Files kept by Rewind").count(),
                kept.len()
            );
            if finished {
                break;
            }
        }
    }
}

#[test]
fn random_histories_with_a_folder_on_c() {
    let mut seed = 11u64;
    let mut random = move |below: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    let commands: [Command; 8] = [
        engine::thaw,
        engine::freeze,
        engine::discard,
        engine::rollback,
        engine::repair,
        ADD,
        REMOVE,
        DELETE,
    ];
    let mut done = [0; 8];
    for history in 0..500 {
        let mut sim = match history % 2 {
            0 => Sim::with(&[GAMES]),
            _ => Sim::with_setup_folder(GAMES),
        };
        sim.plug_pulled = random(2) == 0;
        let mut before = timeline(&mut sim, None).unwrap();
        for step in 100..150 {
            if before.places[GAMES].0 && random(2) == 0 {
                sim.write(GAMES, step);
                before.places.get_mut(GAMES).unwrap().1.insert(step);
            }
            if before.thawed && random(2) == 0 {
                sim.install(step);
                before.content.insert(step);
            }
            if random(6) == 0 {
                sim.start_from_menu(BootTarget::Original);
            }
            let index = random(commands.len());
            let allowed = commands[index](&mut sim.clone(), true).unwrap().ok;
            done[index] += usize::from(allowed);
            let command = allowed.then_some((commands[index], random(2) == 0));
            let after = timeline(&mut sim.clone(), command).unwrap();
            for cut in 0..random(3) {
                sim.fuse = Some(random(30));
                timeline(&mut sim, if cut == 0 { command } else { None });
            }
            let cut = sim.fuse.take().is_some();
            let now = timeline(&mut sim, if cut { None } else { command }).unwrap();
            assert!(
                now == after || (cut && now == before),
                "{now:?}\nwanted {after:?}\nor {before:?}"
            );
            before = now;
        }
    }
    assert!(done.iter().all(|n| *n > 100), "{done:?}");
}

#[test]
#[ignore = "takes long, for before a release"]
fn full_sweep() {
    sim::full_sweep();
}
