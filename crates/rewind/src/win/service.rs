//! The service: runs the boot rules once, then does owner commands for standard accounts.

use super::lock::Lock;
use super::pipe::{self, Gate};
use super::platform::{self, Win};
use super::{disk, is_admin, log, places, registry};
use crate::checks::{self, GB, Space};
use crate::names::{FOLDER, SERVICE, vhd_path};
use anyhow::{Context, Result, bail};
use rewind_core::engine;
use std::ffi::OsString;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

/// Noted for this start of Windows only.
const PREPARED: &str = "Prepared";

define_windows_service!(ffi_main, service_main);

pub fn run() -> Result<()> {
    if !is_admin() {
        bail!("Only Windows starts this.");
    }
    service_dispatcher::start(SERVICE, ffi_main).context("Only Windows starts this")
}

fn service_main(_: Vec<OsString>) {
    let handler = |control| match control {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(handle) = service_control_handler::register(SERVICE, handler) else {
        return;
    };
    let report = |state, exit_code| {
        let _ = handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code,
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        });
    };
    report(ServiceState::Running, ServiceExitCode::NO_ERROR);
    // If this fails, taking the lock fails too and reports it.
    let _ = Lock::reserve();
    let gate = Arc::new(Gate::default());
    pipe::serve(Arc::clone(&gate));
    match with_retries() {
        // The next start handles everything else.
        Ok(will_restart) if will_restart => {}
        Ok(_) => gate.open(),
        Err(e) => {
            let _ = registry::note_running(
                "Problem",
                &format!("The next restart may not be clean. {e:#}"),
            );
            // The owner may still be able to fix it.
            gate.open();
        }
    }
    // This thread starts long work for the drives, now and whenever a command asks for it.
    super::work::serve()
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

/// Returns whether the PC is about to restart.
fn on_boot() -> Result<bool> {
    // If someone starts the service again, the rules would see a used session and restart the PC.
    if registry::running(PREPARED).is_some() {
        return Ok(false);
    }
    let _lock = Lock::take()?;
    let mut win = Win::open()?;
    let Some(from) = vhd_path(win.booted) else {
        bail!("The service is running in the original Windows")
    };
    // Only for the warning about a full disk, so it must not stop the rules.
    if let Err(e) = platform::note_free_at_start() {
        log::write(&win.paths, &format!("{e:#}"));
    }
    let result = engine::on_boot(&mut win);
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
    match win.space() {
        Ok((free, need)) => match checks::space(free, need) {
            Space::Enough => log::write(
                &win.paths,
                &format!("{} GB are free on the real disk.", free / GB),
            ),
            Space::Low(text) | Space::Full(text) => log::write(&win.paths, &text),
        },
        Err(e) => log::write(&win.paths, &format!("{e:#}")),
    }
    registry::note_running("BootedFrom", &from)?;
    // Without the letter, which is taken away.
    let volume = disk::volume_of(win.paths.root())?;
    registry::note_running("Folder", &format!("{volume}{FOLDER}"))?;
    let outcome = result?;
    if !outcome.ok {
        registry::note_running("Problem", &outcome.message)?;
    }
    registry::note_running(PREPARED, "yes")?;
    Ok(outcome.will_restart)
}
