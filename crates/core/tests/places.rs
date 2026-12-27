//! Frozen drives and folders, together with Windows, through power cuts.

mod sim;

use rewind_core::engine;
use rewind_core::platform::Platform;
use rewind_core::status::{DriveMode, Outcome, Protection, Service, Status};
use rewind_core::types::{BootTarget, Booted, PlaceId, Stage};
use sim::{Command, GB, Rest, Sim, cut_everywhere, timeline};

const D: &str = "D:";
const DOCS: &str = r"E:\Docs";
const INSIDE: &str = r"D:\Docs";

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

const FREEZE_D: Command = |p, r| {
    let ordered = engine::set_drive(p, 'D', DriveMode::Frozen, r)?;
    worked(p, ordered, r)
};
const THAW_D: Command = |p, r| {
    let ordered = engine::set_drive(p, 'D', DriveMode::AlwaysThawed, r)?;
    worked(p, ordered, r)
};
const CLEAN_D: Command = |p, r| {
    let ordered = engine::clean_drive(p, 'D')?;
    worked(p, ordered, r)
};
const FREEZE_DOCS: Command = |p, r| {
    let ordered = engine::add_folder(p, DOCS, DriveMode::Frozen, r)?;
    worked(p, ordered, r)
};
const FREEZE_INSIDE: Command = |p, r| {
    let ordered = engine::add_folder(p, INSIDE, DriveMode::Frozen, r)?;
    worked(p, ordered, r)
};
/// For the folder that was added last.
const REMOVE: Command = |p, r| {
    let id = last_folder(p)?;
    let ordered = engine::remove_folder(p, id, r)?;
    worked(p, ordered, r)
};
const CLEAN_FOLDER: Command = |p, r| {
    let id = last_folder(p)?;
    let ordered = engine::clean_folder(p, id)?;
    worked(p, ordered, r)
};

fn last_folder(p: &dyn Platform) -> anyhow::Result<PlaceId> {
    let places = p.load_state()?.places;
    let folders = places.iter().filter(|p| p.target.to_string().len() > 2);
    Ok(folders.map(|p| p.id).max().unwrap_or(99))
}

type Expected<'a> = &'a [(&'a str, bool, &'a [u32])];

fn rest(thawed: bool, content: &[u32], places: Expected) -> Rest {
    let set = |c: &[u32]| c.iter().copied().collect();
    let place = |(name, kept, c): &(&str, bool, &[u32])| (name.to_string(), (*kept, set(c)));
    Rest {
        thawed,
        content: set(content),
        places: places.iter().map(place).collect(),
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

/// Thawed, with every place frozen and shown from its disk.
fn frozen_places(names: &[&str]) -> Sim {
    let mut sim = Sim::with(names);
    run(&mut sim, engine::thaw);
    // The folder first, because it cannot be added to a drive that is frozen.
    for name in names.iter().rev() {
        let freeze = match *name {
            D => FREEZE_D,
            DOCS => FREEZE_DOCS,
            _ => FREEZE_INSIDE,
        };
        run(&mut sim, freeze);
    }
    sim
}

/// Windows gets change n, and the places get 10 + n, 20 + n...
fn update(sim: &mut Sim, names: &[&str], n: u32) {
    sim.install(n);
    for (index, name) in names.iter().enumerate() {
        sim.write(name, 10 * (index as u32 + 1) + n);
    }
}

/// Frozen, with update 1 on Windows and on every place.
fn updated(names: &[&str]) -> Sim {
    let mut sim = frozen_places(names);
    update(&mut sim, names, 1);
    run(&mut sim, engine::freeze);
    sim
}

/// Windows and every place with exactly these updates.
fn with_updates(thawed: bool, names: &[&str], updates: &[u32]) -> Rest {
    let mut all = rest(thawed, updates, &[]);
    for (index, name) in names.iter().enumerate() {
        let first = 10 * (index as u32 + 1);
        let content = [0].iter().chain(updates).map(|n| first + n).collect();
        all.places.insert(name.to_string(), (thawed, content));
    }
    all
}

fn status(sim: &Sim) -> Status {
    let mut status = engine::status(Some(&sim.state), sim.booted, Service::Done);
    let drives = sim
        .places
        .iter()
        .filter(|(name, place)| name.len() == 2 && !place.missing);
    let facts = |(name, _): (&String, _)| sim.drive_facts(name.chars().next().unwrap()).unwrap();
    let drives: Vec<_> = drives.map(facts).collect();
    let places = sim
        .state
        .places
        .iter()
        .map(|p| (p.id, sim.place_facts(p).unwrap()));
    let places: Vec<_> = places.collect();
    engine::fill_places(&mut status, Some(&sim.state), &drives, &places, &[]);
    status
}

/// Every flow with one and with two places. Windows and the places must change together.
#[test]
fn windows_and_places_agree() {
    std::thread::scope(|threads| {
        for names in [&[D][..], &[DOCS], &[D, DOCS], &[D, INSIDE]] {
            threads.spawn(|| places_agree(names));
        }
    });
}

fn places_agree(names: &[&'static str]) {
    let frozen = updated(names);
    let one = |thawed| with_updates(thawed, names, &[1]);
    cut_everywhere(frozen.clone(), None, one(false), one(false));
    cut_everywhere(frozen.clone(), Some(engine::thaw), one(false), one(true));

    let mut thawed = frozen;
    run(&mut thawed, engine::thaw);
    update(&mut thawed, names, 2);
    let two = |thawed| with_updates(thawed, names, &[1, 2]);
    cut_everywhere(thawed.clone(), None, two(true), two(true));
    cut_everywhere(thawed.clone(), Some(engine::freeze), two(true), two(false));
    cut_everywhere(thawed.clone(), Some(engine::discard), two(true), one(false));
    let mut damaged = thawed.clone();
    damaged.cannot_lock = true;
    cut_everywhere(damaged.clone(), Some(engine::freeze), two(true), two(true));
    damaged.no_room = true;
    assert!(damaged.command(engine::freeze, false));
    assert!(damaged.start_without_way_back());
    assert!(names.iter().all(|name| !damaged.shows_originals(name)));
    damaged.no_room = false;
    cut_everywhere(damaged.clone(), None, two(true), two(true));
    damaged.cannot_lock = false;
    cut_everywhere(damaged, None, two(false), two(false));
    let mut original = thawed.clone();
    original.start_from_menu(BootTarget::Original);
    cut_everywhere(
        original.clone(),
        Some(engine::discard),
        two(true),
        one(false),
    );
    cut_everywhere(original, Some(engine::repair), two(true), two(true));

    run(&mut thawed, engine::freeze);
    cut_everywhere(
        thawed.clone(),
        Some(engine::rollback),
        two(false),
        one(false),
    );
    thawed.start_from_menu(BootTarget::Original);
    cut_everywhere(
        thawed.clone(),
        Some(engine::rollback),
        two(false),
        one(false),
    );
    cut_everywhere(thawed, Some(engine::repair), two(false), two(false));
}

#[test]
fn first_freeze_of_a_drive_and_a_folder() {
    let names = [D, DOCS];
    let mut sim = Sim::with(&names);
    refused(&sim, FREEZE_D);
    run(&mut sim, engine::thaw);
    let same = with_updates(true, &names, &[]);
    cut_everywhere(sim.clone(), Some(FREEZE_D), same.clone(), same.clone());
    assert!(sim.command(FREEZE_D, false));
    cut_everywhere(sim.clone(), Some(FREEZE_DOCS), same.clone(), same.clone());
    assert!(sim.command(FREEZE_DOCS, false));
    assert!(sim.state.places.iter().all(|p| p.stage == Stage::Copied));
    // Both switch at the same start as Windows is frozen.
    let frozen = with_updates(false, &names, &[]);
    cut_everywhere(
        sim.clone(),
        Some(engine::freeze),
        same.clone(),
        frozen.clone(),
    );
    cut_everywhere(sim, Some(engine::discard), same, frozen);
}

#[test]
fn setup_freezes_from_the_original_windows() {
    let mut sim = Sim::with(&[D, DOCS]);
    sim.start_from_menu(BootTarget::Original);
    assert!(sim.command(FREEZE_D, false) && sim.command(FREEZE_DOCS, false));
    assert_eq!(sim.start(), Some(with_updates(false, &[D, DOCS], &[])));
}

#[test]
fn files_saved_while_copying_are_not_lost() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_D, false));
    sim.write(D, 11);
    assert_eq!(sim.start(), Some(rest(true, &[], &[(D, true, &[10, 11])])));
    assert_eq!(sim.state.places[0].stage, Stage::Working);
}

#[test]
fn a_drive_in_use_at_the_switch_stays_as_it_was() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_D, false));
    sim.place(D).in_use = true;
    sim.expected_problems = vec![D.into()];
    for _ in 0..5 {
        assert_eq!(sim.start(), Some(rest(true, &[], &[(D, true, &[10])])));
    }
    sim.place(D).in_use = false;
    sim.expected_problems.clear();
    sim.start().unwrap();
    assert_eq!(sim.state.places[0].stage, Stage::Working);
}

#[test]
fn a_copy_goes_on_after_a_power_cut_and_can_be_cancelled() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    sim.fuse = Some(1);
    assert!(!sim.command(FREEZE_D, false));
    sim.fuse = None;
    sim.worker = false;
    sim.start().unwrap();
    let seen = status(&sim);
    assert_eq!(seen.protection, Protection::Thawed);
    let drive = &seen.drives[0];
    assert_eq!(
        (drive.mode, drive.prepared),
        (DriveMode::AlwaysThawed, false)
    );
    assert!(drive.note.as_ref().unwrap().contains("not FROZEN yet"));

    let mut goes_on = sim.clone();
    engine::finish_work(&mut goes_on).unwrap();
    assert_eq!(status(&goes_on).drives[0].next_mode, DriveMode::Frozen);
    goes_on.start().unwrap();
    assert_eq!(goes_on.state.places[0].stage, Stage::Working);

    let same = rest(true, &[], &[(D, true, &[10])]);
    let mut cutting = sim.clone();
    cutting.worker = true;
    cut_everywhere(cutting, Some(THAW_D), same.clone(), same);
    let (place, _) = engine::next_work(&sim).unwrap().unwrap();
    assert!(sim.command(THAW_D, false));
    assert!(sim.place_files(D).is_empty());
    let late = engine::work_finished(&mut sim, place.id, Ok(GB)).unwrap();
    assert!(late.message.contains("cancelled"));
    assert_eq!(sim.state.places[0].stage, Stage::Returned);
    assert!(engine::next_work(&sim).unwrap().is_none());
    // The same drive once more. The old result must not count for the new copy.
    assert!(
        engine::set_drive(&mut sim, 'D', DriveMode::Frozen, false)
            .unwrap()
            .ok
    );
    engine::work_finished(&mut sim, place.id, Ok(GB)).unwrap();
    assert_eq!(sim.state.places[0].stage, Stage::Copying);
}

#[test]
fn a_letter_taken_away_before_the_switch_comes_back() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_D, false));
    sim.fuse = Some(0);
    assert!(sim.start().is_none());
    sim.fuse = None;
    sim.start_from_menu(BootTarget::Original);
    assert!(sim.command(THAW_D, false));
    assert_eq!(sim.start(), Some(rest(true, &[], &[(D, true, &[10])])));
}

#[test]
fn a_failed_copy_is_explained_and_waits_for_the_owner() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    sim.place(D).unreadable = true;
    let outcome = FREEZE_D(&mut sim, true).unwrap();
    assert!(
        !outcome.ok && outcome.message.contains("encrypted"),
        "{}",
        outcome.message
    );
    assert_eq!(sim.start(), Some(rest(true, &[], &[(D, true, &[10])])));
    assert!(engine::next_work(&sim).unwrap().is_none());
    let seen = status(&sim);
    assert_eq!(seen.protection, Protection::Problem);
    assert!(seen.problem.unwrap().contains("encrypted"));
    assert!(seen.drives[0].note.as_ref().unwrap().contains("encrypted"));

    let mut cancelled = sim.clone();
    assert!(cancelled.command(THAW_D, false));
    assert_eq!(status(&cancelled).protection, Protection::Thawed);
    sim.place(D).unreadable = false;
    run(&mut sim, FREEZE_D);
    assert_eq!(sim.state.places[0].stage, Stage::Working);
}

#[test]
fn switching_a_prepared_drive() {
    let mut sim = updated(&[D, DOCS]);
    let docs = (DOCS, false, &[20, 21][..]);
    let frozen = rest(false, &[1], &[(D, false, &[10, 11]), docs]);
    let always = rest(false, &[1], &[(D, true, &[10, 11]), docs]);
    cut_everywhere(sim.clone(), Some(THAW_D), frozen, always);

    run(&mut sim, THAW_D);
    sim.write(D, 12);
    let always = rest(false, &[1], &[(D, true, &[10, 11, 12]), docs]);
    let frozen = rest(false, &[1], &[(D, false, &[10, 11, 12]), docs]);
    cut_everywhere(sim, Some(FREEZE_D), always, frozen);
}

#[test]
fn an_always_thawed_drive_is_never_touched() {
    let mut sim = updated(&[D]);
    run(&mut sim, engine::thaw);
    sim.write(D, 12);
    run(&mut sim, THAW_D);
    sim.write(D, 13);
    let kept = rest(false, &[1], &[(D, true, &[10, 11, 12, 13])]);
    assert_eq!(run(&mut sim, engine::discard), kept);
    let kept = rest(false, &[], &[(D, true, &[10, 11, 12, 13])]);
    assert_eq!(run(&mut sim, engine::rollback), kept);
}

#[test]
fn rollback_stops_at_the_moment_a_drive_was_frozen() {
    let mut added_later = updated(&[D]);
    let back = rest(false, &[], &[(D, false, &[10])]);
    assert_eq!(run(&mut added_later, engine::rollback), back);

    let mut switched = updated(&[D]);
    run(&mut switched, THAW_D);
    switched.write(D, 15);
    run(&mut switched, FREEZE_D);
    run(&mut switched, engine::thaw);
    switched.install(2);
    switched.write(D, 16);
    run(&mut switched, engine::freeze);
    for windows in [&[1][..], &[]] {
        let back = rest(false, windows, &[(D, false, &[10, 11, 15])]);
        assert_eq!(run(&mut switched, engine::rollback), back);
    }
}

#[test]
fn old_files_are_offered_only_when_the_disk_has_proven_itself() {
    // Whatever is offered works, and whatever is not offered is refused.
    let offered = |sim: &Sim| {
        let seen = status(sim);
        let folder = seen.folders.first().and_then(|f| f.old_files_gb);
        let offers = (seen.drives[0].old_files_gb, folder);
        for (offer, command) in [(offers.0, CLEAN_D), (offers.1, CLEAN_FOLDER)] {
            match offer {
                None => drop(refused(sim, command)),
                Some(_) => assert!(sim.clone().command(command, false)),
            }
        }
        offers
    };
    let names = [D, DOCS];
    let mut sim = Sim::with(&names);
    run(&mut sim, engine::thaw);
    assert_eq!(offered(&sim), (None, None));
    assert!(sim.command(FREEZE_D, false) && sim.command(FREEZE_DOCS, false));
    assert_eq!(offered(&sim), (None, None), "still using the originals");
    sim.start();
    assert_eq!(offered(&sim), (None, None), "no restart since the switch");
    sim.start();
    assert_eq!(offered(&sim), (Some(1), Some(1)));
    let mut original = sim.clone();
    original.start_from_menu(BootTarget::Original);
    assert_eq!(offered(&original), (None, None));

    let mut broken = sim.clone();
    broken.place(D).cannot_attach = true;
    broken.expected_problems = vec![D.into()];
    broken.start();
    assert_eq!(offered(&broken), (None, Some(1)));
    broken.place(D).cannot_attach = false;
    broken.expected_problems.clear();
    broken.start();
    assert_eq!(offered(&broken), (Some(1), Some(1)));

    let same = with_updates(true, &names, &[]);
    cut_everywhere(sim.clone(), Some(CLEAN_D), same.clone(), same);
    // Saved in the original Windows after the move, so there is no copy of it.
    sim.place(D).originals.insert(77);
    let outcome = CLEAN_D(&mut sim, false).unwrap();
    assert!(
        outcome.ok && outcome.message.contains("except 1"),
        "{}",
        outcome.message
    );
    assert_eq!(sim.place(D).originals, [77].into());
    assert_eq!(offered(&sim), (None, Some(1)));
}

#[test]
fn a_broken_drive_is_named_and_everything_else_goes_on() {
    for missing in [true, false] {
        let mut sim = updated(&[D, DOCS]);
        sim.place(D).missing = missing;
        sim.place(D).cannot_attach = !missing;
        sim.expected_problems = vec![D.into()];
        let without = rest(false, &[1], &[(DOCS, false, &[20, 21])]);
        for _ in 0..6 {
            assert_eq!(sim.start(), Some(without.clone()));
            let seen = status(&sim);
            assert_eq!(seen.protection, Protection::Problem);
            assert!(seen.problem.unwrap().contains("D:"));
            assert_eq!(seen.drives.len(), 1);
        }
        let mut thawed = sim.clone();
        assert!(run(&mut thawed, engine::thaw).thawed);
        thawed.install(2);
        thawed.write(DOCS, 22);

        for (mut sim, thawed) in [(sim, false), (thawed, true)] {
            let docs: &[u32] = if thawed { &[20, 21, 22] } else { &[20, 21] };
            let windows: &[u32] = if thawed { &[1, 2] } else { &[1] };
            sim.place(D).missing = false;
            sim.place(D).cannot_attach = false;
            sim.expected_problems.clear();
            let all = rest(
                thawed,
                windows,
                &[(D, thawed, &[10, 11]), (DOCS, thawed, docs)],
            );
            assert_eq!(sim.start(), Some(all));
            assert_ne!(status(&sim).protection, Protection::Problem);
        }
    }
}

#[test]
fn a_folder_waits_for_its_drive() {
    let mut sim = updated(&[D, INSIDE]);
    sim.place(D).cannot_attach = true;
    sim.expected_problems = vec![D.into(), INSIDE.into()];
    assert_eq!(sim.start(), Some(rest(false, &[1], &[])));
}

#[test]
fn a_drive_that_left_rewind_may_be_taken_out_of_the_pc() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_D, false) && sim.command(THAW_D, false));
    sim.place(D).missing = true;
    sim.start_from_menu(BootTarget::Layer(1));
    let outcome = engine::on_boot(&mut sim).unwrap();
    assert!(outcome.ok, "{}", outcome.message);
    assert!(status(&sim).drives.is_empty());
    assert_eq!(status(&sim).protection, Protection::Thawed);
}

#[test]
fn removing_a_folder() {
    let names = [D, DOCS];
    let mut sim = updated(&names);
    refused(&sim, REMOVE);
    run(&mut sim, engine::thaw);
    update(&mut sim, &names, 2);
    let before = with_updates(true, &names, &[1, 2]);
    cut_everywhere(sim.clone(), Some(REMOVE), before.clone(), before.clone());

    assert!(sim.command(REMOVE, false));
    assert!(status(&sim).folders[0].cannot_change.is_some());
    // The folder leaves with what belongs to the Windows that starts next.
    for (finish, updates) in [
        (engine::freeze as Command, &[1, 2][..]),
        (engine::discard, &[1]),
    ] {
        let mut after = with_updates(false, &names, updates);
        after.places.get_mut(DOCS).unwrap().0 = true;
        cut_everywhere(sim.clone(), Some(finish), before.clone(), after);

        let mut sim = sim.clone();
        run(&mut sim, finish);
        assert_eq!(sim.state.places.len(), 1);
        assert!(sim.place_files(DOCS).is_empty() && status(&sim).folders.is_empty());
        sim.write(DOCS, 24);
        assert!(sim.start().unwrap().places[DOCS].1.contains(&24));
    }
}

#[test]
fn removing_a_folder_that_was_not_switched_yet() {
    let mut sim = Sim::with(&[DOCS]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_DOCS, false));
    let same = rest(true, &[], &[(DOCS, true, &[10])]);
    cut_everywhere(sim.clone(), Some(REMOVE), same.clone(), same);
    assert!(sim.command(REMOVE, false));
    assert!(sim.state.places.is_empty() && sim.place_files(DOCS).is_empty());
}

#[test]
fn numbers_of_folders_are_not_used_twice() {
    let mut sim = frozen_places(&[DOCS]);
    run(&mut sim, REMOVE);
    run(&mut sim, FREEZE_DOCS);
    assert_eq!(sim.state.places[0].id, 1);
}

#[test]
fn a_drive_changing_around_a_folder() {
    let names = [D, INSIDE];
    let mut sim = Sim::with(&names);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_INSIDE, false));
    refused(&sim, FREEZE_D);
    sim.start();
    assert!(!status(&sim).folders[0].follows_drive);

    let same = with_updates(true, &names, &[]);
    cut_everywhere(sim.clone(), Some(FREEZE_D), same.clone(), same.clone());
    let folder_files = sim.place_files(INSIDE);
    run(&mut sim, FREEZE_D);
    assert!(status(&sim).folders[0].follows_drive);
    assert_eq!(sim.place_files(INSIDE), folder_files);
    assert!(refused(&sim, REMOVE).contains("D:"));

    let both = with_updates(false, &names, &[]);
    cut_everywhere(sim.clone(), Some(engine::freeze), same, both.clone());
    run(&mut sim, engine::freeze);
    let folder_only = rest(false, &[], &[(D, true, &[10]), (INSIDE, false, &[20])]);
    cut_everywhere(sim.clone(), Some(THAW_D), both, folder_only);
    run(&mut sim, THAW_D);
    assert!(!status(&sim).folders[0].follows_drive);
    run(&mut sim, engine::thaw);
    run(&mut sim, REMOVE);
    assert_eq!(sim.state.places.len(), 1);
}

#[test]
fn a_folder_is_refused_where_it_makes_no_difference() {
    let mut sim = Sim::with(&[D, INSIDE]);
    refused(&sim, FREEZE_INSIDE);
    run(&mut sim, engine::thaw);
    refused(&sim, |p, r| {
        engine::add_folder(p, INSIDE, DriveMode::AlwaysThawed, r)
    });
    refused(&sim, |p, r| {
        engine::add_folder(p, r"D:\Windows", DriveMode::Frozen, r)
    });
    refused(&sim, |p, r| {
        engine::add_folder(p, r"C:\Docs", DriveMode::Frozen, r)
    });
    sim.c_is_fixed = true;
    let later = refused(&sim, |p, r| {
        engine::add_folder(p, r"c:\Games", DriveMode::AlwaysThawed, r)
    });
    assert_eq!(
        later,
        "This can be changed only during setup in this version."
    );
    sim.place(D).system = true;
    refused(&sim, FREEZE_D);
    sim.place(D).system = false;
    run(&mut sim, FREEZE_D);
    assert!(refused(&sim, FREEZE_INSIDE).contains("D:"));
}

#[test]
fn uninstall_returns_everything() {
    let names = [D, DOCS];
    let mut sim = updated(&names);
    run(&mut sim, engine::thaw);
    let mut copying = Sim::with(&names);
    run(&mut copying, engine::thaw);
    assert!(copying.command(FREEZE_D, false));
    copying.fuse = Some(1);
    assert!(!copying.command(FREEZE_DOCS, false));
    copying.fuse = None;
    copying.worker = false;
    copying.start();
    let mut cleaned = sim.clone();
    cleaned.start();
    assert!(cleaned.command(CLEAN_D, false));
    let mut always = sim.clone();
    run(&mut always, THAW_D);

    let give_back: Command = |p, _| engine::return_places(p);
    let all: &[u32] = &[1, 2];
    for (mut sim, updates) in [
        (sim, all),
        (cleaned, all),
        (always, all),
        (copying, &all[1..]),
    ] {
        update(&mut sim, &names, 2);
        refused(&sim, give_back);
        sim.start_from_menu(BootTarget::Original);
        let wanted = with_updates(true, &names, updates).places;
        let mut whole = sim.clone();
        whole.ops = 0;
        assert!(whole.command(give_back, false));
        for cut in 0..=whole.ops {
            let mut sim = sim.clone();
            sim.fuse = Some(cut);
            assert_eq!(sim.command(give_back, false), cut == whole.ops);
            sim.fuse = None;
            // Rewind may be started again in between, and nothing may be missing there.
            for start in [false, true] {
                let mut sim = sim.clone();
                if start {
                    assert_eq!(sim.start().unwrap().places, wanted, "cut {cut}");
                    assert_eq!(sim.start().unwrap().places, wanted, "cut {cut}");
                }
                sim.start_from_menu(BootTarget::Original);
                assert!(sim.command(give_back, false));
                for name in names {
                    assert_eq!(sim.place(name).originals, wanted[name].1, "cut {cut}");
                    assert!(sim.place_files(name).is_empty());
                }
            }
        }
    }
}

#[test]
fn status_names_what_the_owner_needs() {
    let mut sim = updated(&[D, DOCS]);
    let seen = status(&sim);
    assert_eq!(seen.protection, Protection::Frozen);
    let folder = &seen.folders[0];
    assert_eq!((folder.path.as_str(), folder.size_gb), (DOCS, Some(1)));
    assert!(folder.prepared && folder.cannot_change.is_none() && !folder.follows_drive);
    assert!(sim.command(THAW_D, false));
    let drive = &status(&sim).drives[0];
    assert_eq!(
        (drive.mode, drive.next_mode),
        (DriveMode::Frozen, DriveMode::AlwaysThawed)
    );

    let mut original = sim.clone();
    original.start_from_menu(BootTarget::Original);
    let seen = status(&original);
    assert_eq!(
        (seen.protection, seen.problem),
        (Protection::Original, None)
    );
    assert!(
        seen.drives[0]
            .note
            .as_ref()
            .unwrap()
            .contains("not up to date")
    );

    let mut full = engine::status(Some(&sim.state), sim.booted, Service::Done);
    let mut places = vec![];
    for place in &sim.state.places {
        let mut facts = sim.place_facts(place).unwrap();
        facts.free_bytes = GB / 2;
        places.push((place.id, facts));
    }
    let outside = [r"C:\Games".to_string()];
    engine::fill_places(&mut full, Some(&sim.state), &[], &places, &outside);
    assert_eq!(full.protection, Protection::Problem);
    assert!(full.problem.unwrap().contains("D: is almost full"));
    let outside = full.folders.last().unwrap();
    assert_eq!(
        (outside.path.as_str(), outside.mode),
        (r"C:\Games", DriveMode::AlwaysThawed)
    );
    assert!(outside.prepared && outside.cannot_change.is_none());
}

#[test]
fn rollback_after_two_updates_and_a_switch() {
    let mut sim = updated(&[D]);
    run(&mut sim, engine::thaw);
    update(&mut sim, &[D], 2);
    run(&mut sim, engine::freeze);
    run(&mut sim, THAW_D);
    sim.write(D, 15);
    run(&mut sim, FREEZE_D);
    let back = rest(false, &[1], &[(D, false, &[10, 11, 12, 15])]);
    assert_eq!(run(&mut sim, engine::rollback), back);
}

/// A PC that cannot reach its thawed Windows must not finish anything with the files of another.
#[test]
fn nothing_is_switched_from_the_wrong_windows() {
    let names = [D, DOCS];
    let mut sim = updated(&names);
    let session = match sim.booted {
        Booted::Session(session) => BootTarget::Session(session),
        _ => panic!("not in a session"),
    };
    run(&mut sim, engine::thaw);
    update(&mut sim, &names, 2);
    assert!(sim.command(REMOVE, false) && sim.command(THAW_D, false));
    for _ in 0..5 {
        sim.start_from_menu(session);
        engine::on_boot(&mut sim).unwrap();
    }
    assert_eq!(sim.start(), Some(with_updates(true, &names, &[1, 2])));
    assert_eq!(
        (sim.state.places.len(), sim.state.places[0].mode),
        (1, DriveMode::AlwaysThawed)
    );
}

#[test]
fn a_letter_comes_back_when_the_second_try_fails() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_D, false));
    sim.fuse = Some(0);
    assert!(sim.start().is_none());
    sim.fuse = None;
    sim.place(D).in_use = true;
    sim.expected_problems = vec![D.into()];
    assert_eq!(sim.start(), Some(rest(true, &[], &[(D, true, &[10])])));
}

#[test]
fn old_originals_are_never_shown_instead() {
    let mut sim = Sim::with(&[D]);
    run(&mut sim, engine::thaw);
    assert!(sim.command(FREEZE_D, false));
    sim.place(D).cannot_attach = true;
    sim.expected_problems = vec![D.into()];
    assert_eq!(sim.start(), Some(rest(true, &[], &[])));

    // The registry of layer 0 still has the letter, and Windows itself cannot be prepared.
    let mut sim = Sim::with(&[D]);
    sim.start_from_menu(BootTarget::Original);
    assert!(sim.command(FREEZE_D, false));
    sim.start().unwrap();
    sim.refresh_fails = true;
    let next = sim.state.fresh;
    sim.start_from_menu(BootTarget::Session(next));
    assert!(sim.shows_originals(D));
    assert!(engine::on_boot(&mut sim).is_err());
    assert!(!sim.shows_originals(D));
}

#[test]
fn random_histories_with_places() {
    let mut seed = 7u64;
    let mut random = move |below: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    let commands: [Command; 11] = [
        engine::thaw,
        engine::freeze,
        engine::discard,
        engine::rollback,
        engine::repair,
        FREEZE_D,
        THAW_D,
        CLEAN_D,
        FREEZE_INSIDE,
        REMOVE,
        CLEAN_FOLDER,
    ];
    let mut done = [0; 11];
    for _ in 0..400 {
        let mut sim = Sim::with(&[D, INSIDE]);
        sim.plug_pulled = random(2) == 0;
        let mut before = timeline(&mut sim, None).unwrap();
        for step in 100..150 {
            for name in [D, INSIDE] {
                if before.places[name].0 && random(2) == 0 {
                    sim.write(name, step);
                    before.places.get_mut(name).unwrap().1.insert(step);
                }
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
                sim.fuse = Some(random(40));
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
    assert!(done.iter().all(|n| *n > 20), "{done:?}");
}

#[test]
#[ignore = "takes long, for before a release"]
fn full_sweep() {
    sim::full_sweep();
}
