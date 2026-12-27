//! Runs the boot table and the owner's commands on a [`Platform`].

use crate::outside;
pub use crate::outside::{delete_copy, keep_copies};
use crate::places;
pub use crate::places::{
    add_folder, clean_drive, clean_folder, fill_places, finish_work, next_work, remove_folder,
    return_places, set_drive, set_folder, work_finished,
};
use crate::platform::{CannotLock, NoWayBack, Platform};
use crate::state::{self, Action, LOCKED_LAYER_STARTED, MAX_AUTOMATIC_REBOOTS, TOO_MANY_REBOOTS};
use crate::status::{Outcome, Protection, Service, Status};
use crate::types::{BootTarget, Booted, Layer, LayerId, Mode, Session, State};
use anyhow::{Context, Result};

/// What the service does at every start.
pub fn on_boot(p: &mut dyn Platform) -> Result<Outcome> {
    let (state, booted, used) = facts(p)?;
    let actions = match not_closed(p, &state, booted) {
        Some(n) => state::close_layer(&state, booted, used, n),
        None => state::on_boot(&state, booted, used),
    };
    let mut will_restart = actions.contains(&Action::Reboot);
    let mut message = match (will_restart, booted) {
        (true, _) => "Restarting to finish preparing this PC.",
        (_, Booted::Session(_)) => "The next start is clean.",
        (_, Booted::Layer(_)) => "Changes are being kept.",
        (_, Booted::Original) => "This is the original Windows. Nothing to do.",
    }
    .to_string();
    let mut ok = true;
    let mut actions = actions.into_iter();
    let mut failed = None;
    while let Some(action) = actions.next() {
        if let Action::Problem(problem) = action {
            (ok, message) = (false, problem);
        } else if let Err(e) = run(p, action) {
            let Some((n, reason)) = cannot_lock(&state, &e) else {
                places::hide_all(p);
                return Err(no_way_back(e, failed.as_deref()));
            };
            let back = state::thaw_again(&state, n, &reason);
            failed = Some(reason.clone());
            will_restart = back.contains(&Action::Reboot);
            (ok, message) = (false, not_locked(&reason));
            actions = back.into_iter();
        }
    }
    if !will_restart && booted != Booted::Original {
        let problems = places::start(p, booted)?;
        if !problems.is_empty() {
            ok = false;
            message = format!("{message} {}", problems.join(" "));
        }
    }
    Ok(Outcome {
        ok,
        message,
        will_restart,
    })
}

/// Starts a new layer in which changes are kept.
pub fn thaw(p: &mut dyn Platform, restart: bool) -> Result<Outcome> {
    let (state, booted, used) = facts(p)?;
    let n = match (state.mode, booted) {
        (Mode::Frozen(n), Booted::Session(_)) => n,
        (Mode::Maintenance(_), Booted::Layer(_)) => return refuse("This PC is already thawed."),
        (Mode::Maintenance(_), _) => {
            return refuse("Thaw was already requested. Restart the PC to finish it.");
        }
        (Mode::Commit(_), _) => return refuse(COMMITTING),
        (_, Booted::Original) => return refuse(NOT_FROM_ORIGINAL),
        (_, Booted::Layer(_)) => return refuse(WRONG_DISK),
    };
    let id = state.next_id();
    let mut next = State {
        mode: Mode::Maintenance(id),
        used_boots: 0,
        ..state
    };
    next.layers.push(Layer {
        id,
        parent: Some(n),
    });

    let mut actions = state::mark(booted, used);
    actions.extend([
        // A thaw cut short by a power loss can leave this file behind.
        Action::DeleteLayer(id),
        Action::CreateLayer { id, parent: n },
        Action::Save(next),
        Action::SetDefault(BootTarget::Layer(id)),
    ]);
    finish(
        p,
        actions,
        restart,
        "Thawed. Changes are kept from the next start.",
    )
}

/// Locks in the changes of the running layer.
pub fn freeze(p: &mut dyn Platform, restart: bool) -> Result<Outcome> {
    let (state, booted, _) = facts(p)?;
    let n = match (state.mode, booted) {
        (Mode::Maintenance(n), Booted::Layer(id)) if n == id => n,
        (Mode::Frozen(_), _) => return refuse("This PC is already frozen."),
        (Mode::Commit(_), _) => return refuse(COMMITTING),
        (_, Booted::Original) => return refuse(NOT_FROM_ORIGINAL),
        (Mode::Maintenance(_), _) => return refuse("Restart the PC to finish thawing first."),
    };
    if let Some(reason) = outside::not_finished(&state, n) {
        return refuse(&reason);
    }
    let fresh = state.fresh;
    let actions = vec![
        Action::Refresh(fresh, state.session_layer),
        Action::Save(State {
            mode: Mode::Commit(n),
            not_locked: None,
            used_boots: 0,
            close_tries: 0,
            ..state
        }),
        Action::SetDefault(BootTarget::Session(fresh)),
    ];
    finish(
        p,
        actions,
        restart,
        "Changes will be locked in. The PC restarts one extra time by itself.",
    )
}

/// Drops the thawed changes. Also works from the original Windows, for when they do not start.
pub fn discard(p: &mut dyn Platform, restart: bool) -> Result<Outcome> {
    let (state, booted, used) = facts(p)?;
    let n = match (state.mode, booted) {
        (Mode::Maintenance(n), _) | (Mode::Commit(n), Booted::Original) => n,
        (Mode::Commit(_), _) => return refuse(COMMITTING),
        (Mode::Frozen(_), _) => {
            return refuse("There are no thawed changes to discard. This PC is frozen.");
        }
    };
    let parent = state
        .parent(n)
        .context("state.json: the thawed layer has no parent")?;
    let actions = go_to_layer(state, booted, used, parent);
    finish(p, actions, restart, "The thawed changes are dropped.")
}

/// Goes back to the layer before. Also works from the original Windows, for a bad update.
pub fn rollback(p: &mut dyn Platform, restart: bool) -> Result<Outcome> {
    let (state, booted, used) = facts(p)?;
    let n = match (state.mode, booted) {
        (Mode::Frozen(_), Booted::Layer(_)) => return refuse(WRONG_DISK),
        (Mode::Frozen(n), _) => n,
        (Mode::Maintenance(_), _) => {
            return refuse("This PC is thawed. Use discard to drop the changes.");
        }
        (Mode::Commit(_), _) => return refuse(COMMITTING),
    };
    let Some(parent) = state.parent(n) else {
        return refuse("There is no earlier version to go back to.");
    };
    let actions = go_to_layer(state, booted, used, parent);
    finish(
        p,
        actions,
        restart,
        "Went back to the version before the last update.",
    )
}

/// Rebuilds the sessions, and finishes or resumes whatever was going on.
pub fn repair(p: &mut dyn Platform, restart: bool) -> Result<Outcome> {
    let (state, booted, used) = facts(p)?;
    if booted != Booted::Original {
        return refuse(
            "Repair works only from the original Windows. Use \"Start original Windows\" (rewind.exe original), then try again.",
        );
    }
    if let Mode::Commit(_) = state.mode {
        // As at a start: the thawed layer can still be the default, and it is locked below. The
        // session can be missing, which is a reason to repair.
        let fresh = BootTarget::Session(state.fresh);
        p.set_default(fresh)
            .or_else(|_| p.set_default(BootTarget::Original))
            .context("Could not change what starts next")?;
    }
    let mut committing = state.clone();
    committing.used_boots = 0;
    let actions = match state.mode {
        Mode::Frozen(n) | Mode::Commit(n) => {
            let mut actions = vec![Action::CreateTemplate(n)];
            actions.extend(go_to_layer(state, booted, used, n));
            actions
        }
        Mode::Maintenance(n) => vec![
            Action::CreateTemplate(state.session_layer),
            Action::Refresh(Session::A, state.session_layer),
            Action::Refresh(Session::B, state.session_layer),
            Action::Save(State {
                used_boots: 0,
                ..state
            }),
            Action::SetDefault(BootTarget::Layer(n)),
        ],
    };
    match finish(p, actions, restart, "Repaired.") {
        // Locking in comes first, so nothing else was done yet.
        Err(e) if let Some((n, reason)) = cannot_lock(&committing, &e) => {
            let mut back = state::thaw_again(&committing, n, &reason);
            back.retain(|action| *action != Action::Reboot);
            finish(p, back, restart, &not_locked(&reason))
                .map_err(|e| no_way_back(e, Some(&reason)))
        }
        result => result,
    }
}

/// Whether the PC is protected right now, and what the owner should know if it is not.
pub fn protection(state: &State, booted: Booted, service: Service) -> (Protection, Option<String>) {
    let problem = |text: &str| (Protection::Problem, Some(text.to_string()));
    match (state.mode, booted) {
        (_, Booted::Original) => (Protection::Original, None),
        _ if service == Service::Restarting => (Protection::Finishing, None),
        (Mode::Maintenance(n), Booted::Layer(id)) if n == id => (Protection::Thawed, None),
        (Mode::Frozen(n), Booted::Layer(id)) if state.chain(n).contains(&id) => {
            problem(LOCKED_LAYER_STARTED)
        }
        _ if state.used_boots >= MAX_AUTOMATIC_REBOOTS => problem(TOO_MANY_REBOOTS),
        (Mode::Commit(_), _) => (Protection::Finishing, None),
        (Mode::Maintenance(_), _) => {
            problem("Changes are not kept yet. Restart the PC to finish thawing.")
        }
        (Mode::Frozen(_), Booted::Layer(_)) => {
            problem("These changes were dropped. Restart the PC.")
        }
        // Until the service has run, the next start would be this same session again.
        (Mode::Frozen(n), Booted::Session(s))
            if service != Service::Done || state.fresh == s || state.session_layer != n =>
        {
            problem(
                "The next clean start is not ready yet. If this stays for more than a minute, restart the PC.",
            )
        }
        (Mode::Frozen(_), Booted::Session(_)) => (Protection::Frozen, None),
    }
}

/// The part of [`Status`] that does not need Windows. `None` means Rewind is not installed.
/// The caller fills in `warning`, `windows`, `secure_boot` and `free_gb`, and calls [`fill_places`].
pub fn status(state: Option<&State>, booted: Booted, service: Service) -> Status {
    let mut status = Status {
        protection: Protection::NotInstalled,
        problem: None,
        warning: None,
        layer: None,
        layer_count: 0,
        can_roll_back: false,
        booted,
        next_boot: None,
        windows: String::new(),
        secure_boot: None,
        free_gb: 0,
        password_set: false,
        original_password_set: false,
        start_menu: false,
        drives: Vec::new(),
        folders: Vec::new(),
        old_copies: Vec::new(),
    };
    let Some(state) = state else { return status };
    let n = state.layer();
    let frozen = matches!(state.mode, Mode::Frozen(_));
    (status.protection, status.problem) = protection(state, booted, service);
    if status.protection == Protection::Thawed {
        status.warning = state.not_locked.as_deref().map(not_locked);
    }
    status.layer = Some(n);
    status.layer_count = state.chain(n).len() as u32;
    status.can_roll_back =
        frozen && state.parent(n).is_some() && !matches!(booted, Booted::Layer(_));
    status.next_boot = Some(match (state.mode, booted) {
        (Mode::Maintenance(n), _) => BootTarget::Layer(n),
        (Mode::Frozen(n), Booted::Layer(id)) if state.chain(n).contains(&id) => {
            BootTarget::Original
        }
        _ => BootTarget::Session(state.fresh),
    });
    status
}

/// The layer that is about to be locked in, if it must close once more before that. The count makes
/// sure that this ends.
fn not_closed(p: &dyn Platform, state: &State, booted: Booted) -> Option<LayerId> {
    match (state.mode, booted) {
        (Mode::Commit(n), Booted::Session(_)) if state::may_close(state) => {
            (!p.closed_cleanly(n).unwrap_or(true)).then_some(n)
        }
        _ => None,
    }
}

/// The layer that cannot be locked in, and why.
fn cannot_lock(state: &State, error: &anyhow::Error) -> Option<(LayerId, String)> {
    match (state.mode, error.downcast_ref()) {
        (Mode::Commit(n), Some(CannotLock(reason))) => Some((n, reason.clone())),
        _ => None,
    }
}

/// `reason` is `None` if this error has nothing to do with a failed freeze.
fn no_way_back(error: anyhow::Error, reason: Option<&str>) -> anyhow::Error {
    let Some(reason) = reason else {
        return error;
    };
    let mut problem = format!("{error:#}");
    if !problem.ends_with('.') {
        problem.push('.');
    }
    // What comes after the first sentence is about a new freeze, and would ask for other GB.
    let cause = reason.split_inclusive(". ").next().unwrap_or_default();
    let why = format!("Why the freeze failed: {}", cause.trim_end());
    NoWayBack { problem, why }.into()
}

fn not_locked(reason: &str) -> String {
    format!(
        "\"Freeze PC\" did not work, so this PC is THAWED again. Your changes are still there. \
         {reason} After that is solved, freeze this PC again. Or delete the changes to go back to \
         the last frozen state."
    )
}

const COMMITTING: &str =
    "An update is being locked in. Restart the PC and wait until it is frozen, then try again.";
const NOT_FROM_ORIGINAL: &str =
    "This is the original Windows. Restart the PC normally and try again.";
const WRONG_DISK: &str =
    "This PC was started from the wrong disk. Restart it normally and try again.";

pub(crate) fn facts(p: &dyn Platform) -> Result<(State, Booted, bool)> {
    let booted = p.booted()?;
    let used = matches!(booted, Booted::Session(_)) && p.session_used()?;
    Ok((p.load_state()?, booted, used))
}

/// Freezes on `layer` and rebuilds every session that is not running.
fn go_to_layer(state: State, booted: Booted, used: bool, layer: LayerId) -> Vec<Action> {
    let closed = match booted {
        Booted::Session(running) => vec![running.other()],
        _ => vec![Session::A, Session::B],
    };
    let fresh = closed[0];
    // Saved before the sessions change, with the old `session_layer`, so that after a power cut
    // no session is trusted until both are known to be built on `layer`.
    let mut going = State {
        mode: Mode::Frozen(layer),
        not_locked: None,
        used_boots: 0,
        close_tries: 0,
        ..state
    };
    outside::stop_moving(&mut going);
    let there = State {
        session_layer: layer,
        fresh,
        ..going.clone()
    };

    let mut actions = state::mark(booted, used);
    actions.push(Action::Save(going));
    actions.extend(closed.into_iter().map(|s| Action::Refresh(s, layer)));
    actions.extend([
        Action::Save(there),
        Action::SetDefault(BootTarget::Session(fresh)),
    ]);
    actions
}

pub(crate) fn refuse(message: &str) -> Result<Outcome> {
    Ok(Outcome {
        ok: false,
        message: message.into(),
        will_restart: false,
    })
}

pub(crate) fn finish(
    p: &mut dyn Platform,
    actions: Vec<Action>,
    restart: bool,
    done: &str,
) -> Result<Outcome> {
    for action in actions {
        run(p, action)?;
    }
    if restart {
        p.reboot()
            .context("Everything is ready, but the PC could not restart. Restart it by hand")?;
    }
    let next = if restart {
        "The PC is restarting."
    } else {
        "Restart the PC to finish."
    };
    Ok(Outcome {
        ok: true,
        message: format!("{done} {next}"),
        will_restart: restart,
    })
}

fn run(p: &mut dyn Platform, action: Action) -> Result<()> {
    match action {
        Action::MarkUsed => p
            .mark_session_used()
            .context("Could not mark this session as used"),
        Action::Refresh(session, layer) => p
            .refresh_session(session, layer)
            .context("Could not prepare a clean session"),
        Action::CreateTemplate(id) => p
            .create_template(id)
            .with_context(|| format!("Could not lock in layer {id}")),
        Action::UnlockLayer(id) => p.unlock_layer(id),
        Action::CreateLayer { id, parent } => p
            .create_layer(id, parent)
            .with_context(|| format!("Could not create layer {id}")),
        Action::DeleteLayer(id) => p
            .delete_layer(id)
            .with_context(|| format!("Could not delete old layer {id}")),
        Action::Save(state) => p.save_state(&state).context("Could not save the state"),
        Action::SetDefault(target) => p
            .set_default(target)
            .context("Could not change what starts next"),
        Action::Reboot => p.reboot().context("Could not restart the PC"),
        Action::Problem(_) => Ok(()),
    }
}
