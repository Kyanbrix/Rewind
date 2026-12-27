//! The service: runs the boot rules once, then does owner commands for standard accounts.

use super::lock::Lock;
use super::pipe::{self, Gate};
use super::platform::{self, Win};
use super::registry::{PREPARED, RESTARTING};
use super::{disk, is_admin, log, places, registry};
use crate::checks::{self, GB, Space};
use crate::names::{FOLDER, SERVICE, vhd_path};
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use rewind_core::platform::NoWayBack;
use std::ffi::OsString;
use std::panic;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
    ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

define_windows_service!(ffi_main, service_main);

pub fn run() -> Result<()> {
    if !is_admin() {
        bail!("Only Windows starts this.");
    }
    service_dispatcher::start(SERVICE, ffi_main).context("Only Windows starts this")
}

/// How long Windows may wait for `prepare_to_stop`. Its own limit is 10 seconds.
const LONGEST_STOP: Duration = Duration::from_secs(60);

fn service_main(_: Vec<OsString>) {
    let own = Arc::new(OnceLock::new());
    let shared = Arc::clone(&own);
    let handler = move |control| match control {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        // Windows is about to stop, and waits until this service has.
        ServiceControl::Preshutdown => {
            if let Some(&handle) = shared.get() {
                thread::spawn(move || {
                    report(handle, ServiceState::StopPending);
                    let _ = panic::catch_unwind(prepare_to_stop);
                    report(handle, ServiceState::Stopped);
                });
            }
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(handle) = service_control_handler::register(SERVICE, handler) else {
        return;
    };
    let _ = own.set(handle);
    report(handle, ServiceState::Running);
    if let Err(e) = allow_longer_stop() {
        log::note(&format!("{e:#}"));
    }
    // The tray waits for changes of this value, and can start before the first notice.
    let _ = registry::note_running(super::watch::NOTICE, "");
    // If this fails, taking the lock fails too and reports it.
    let _ = Lock::reserve();
    let gate = Arc::new(Gate::default());
    pipe::serve(Arc::clone(&gate));
    match with_retries() {
        // The next start handles everything else.
        Ok(will_restart) if will_restart => {}
        Ok(_) => gate.open(),
        Err(e) => {
            if let Some(no_way) = e.downcast_ref::<NoWayBack>() {
                let _ = registry::note_running(registry::WHY_NOT_LOCKED, &no_way.why);
            }
            let _ = registry::note_running(
                "Problem",
                &format!("The next restart may not be clean. {e:#}"),
            );
            // The owner may still be able to fix it.
            gate.open();
        }
    }
    if let Err(e) = super::watch::start() {
        log::note(&format!("{e:#}"));
    }
    // This thread starts long work for the drives, now and whenever a command asks for it.
    super::work::serve()
}

fn report(handle: ServiceStatusHandle, state: ServiceState) {
    let is_running = state == ServiceState::Running;
    let is_stopping = state == ServiceState::StopPending;
    let _ = handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if is_running {
            ServiceControlAccept::PRESHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::NO_ERROR,
        checkpoint: is_stopping.into(),
        wait_hint: if is_stopping {
            LONGEST_STOP
        } else {
            Duration::ZERO
        },
        process_id: None,
    });
}

fn allow_longer_stop() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    manager
        .open_service(SERVICE, ServiceAccess::CHANGE_CONFIG)?
        .set_preshutdown_timeout(LONGEST_STOP)
        .context("Could not ask Windows for more time before it stops")
}

/// Does nothing if the boot rules did not finish: the next start runs them again.
fn prepare_to_stop() {
    let check = || {
        let _lock = Lock::take()?;
        match registry::running(PREPARED) {
            Some(note) if note != RESTARTING => Win::open()?.check_before_stop(),
            _ => Ok(()),
        }
    };
    if let Err(e) = check() {
        log::note(&format!("Could not check the next start: {e:#}"));
    }
}

/// Disks can still be appearing this early.
fn with_retries() -> Result<bool> {
    let mut result = on_boot();
    for wait in [1, 2, 5, 10, 20, 30] {
        if result.is_ok() {
            break;
        }
        thread::sleep(Duration::from_secs(wait));
        result = on_boot();
    }
    result
}

fn note_start(win: &Win, from: &str) -> Result<()> {
    registry::note_running("BootedFrom", from)?;
    // Without the letter, which is taken away.
    let volume = disk::volume_of(win.paths.root())?;
    registry::note_running("Folder", &format!("{volume}{FOLDER}"))
}

/// Returns whether the PC is about to restart.
fn on_boot() -> Result<bool> {
    // If someone starts the service again, the rules would see a used session and restart the PC.
    if let Some(note) = registry::running(PREPARED) {
        return Ok(note == RESTARTING);
    }
    let _lock = Lock::take()?;
    let mut win = Win::open()?;
    let Some(from) = vhd_path(win.booted) else {
        bail!("The service is running in the original Windows")
    };
    // First, because without these notes `status` cannot tell that the rules can take minutes. An
    // error counts only after the rules, which matter more.
    let noted = note_start(&win, &from);
    // Only for the warning about a full disk.
    if let Err(e) = platform::note_free_at_start() {
        log::write(&win.paths, &format!("{e:#}"));
    }
    let result = engine::on_boot(&mut win);
    // At once, because the saved state already looks finished.
    let noted = match &result {
        Ok(o) if o.will_restart => noted.and(registry::note_running(PREPARED, RESTARTING)),
        _ => noted,
    };
    // Until here a session that was cut off still has its full size.
    let seconds = unsafe { GetTickCount64() } / 1000;
    places::note_bitlocker()?;
    match &result {
        Ok(o) => log::write(
            &win.paths,
            &format!(
                "Started from {from}: {} Done {seconds} s after Windows started.",
                o.message
            ),
        ),
        Err(e) => log::write(&win.paths, &format!("Started from {from}, failed: {e:#}")),
    }
    // After the rules, because they lock layers in and delete them.
    if let Err(e) = platform::note_kept(&win.paths) {
        log::write(&win.paths, &format!("{e:#}"));
    }
    match win.space() {
        // A disk that was cut off can still have its full size until the restart.
        _ if result.as_ref().is_ok_and(|o| o.will_restart) => {}
        Ok((free, need)) => match checks::space(free, need) {
            Space::Enough => log::write(
                &win.paths,
                &format!("{} GB are free on the real disk.", free / GB),
            ),
            Space::Low(text) | Space::Full(text) => log::write(&win.paths, &text),
        },
        Err(e) => log::write(&win.paths, &format!("{e:#}")),
    }
    let outcome = result?;
    noted?;
    if !outcome.ok {
        registry::note_running("Problem", &outcome.message)?;
    }
    if outcome.ok
        && !outcome.will_restart
        && let Err(e) = win.check_thawed_size()
    {
        log::write(&win.paths, &format!("{e:#}"));
    }
    if !outcome.will_restart {
        registry::note_running(PREPARED, "yes")?;
    }
    Ok(outcome.will_restart)
}
