//! The window for the shop owner. It shows what `rewind.exe` reports and runs its commands.
//!
//! `rewind-ui --tray` shows the icon by the clock.
//!
//! For development: `rewind-ui --demo <state> [--picture FILE.ppm [WIDTH HEIGHT SCALE KEYS]]` and
//! `rewind-ui --tray-picture FILE.ppm`. Only on Windows: `rewind-ui --demo-notice <kind>`.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod accounts;
mod demo;
mod icon;
mod look;
mod model;
mod notice;
mod places;
mod raster;
mod runner;
mod secret;
mod tray;
mod view;
#[cfg(windows)]
mod win;
mod window;

use runner::Rewind;
use std::{process::ExitCode, sync::Arc};
use view::{App, Start};

/// The folder that the owner chose before Windows asked for an administrator. Follows as one
/// argument. The owner still signs in and confirms it.
#[cfg_attr(not(windows), allow(dead_code))]
pub const ADD_FOLDER: &str = "--add-folder";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["--demo", state, rest @ ..] => demo(state, rest),
        ["--tray-picture", path] => window::save_tray_picture(path).map_err(Into::into),
        #[cfg(windows)]
        ["--tray"] => win::tray::run(),
        #[cfg(windows)]
        ["--demo-notice", kind] => win::notice::demo(kind).map_err(Into::into),
        #[cfg(windows)]
        [win::ELEVATED, ..] if !win::is_elevated() => Err("It needs administrator rights.".into()),
        #[cfg(windows)]
        _ if win::must_elevate() => win::open_elevated_window(None)
            .map(drop)
            .map_err(Into::into),
        #[cfg(windows)]
        _ if win::is_already_open(args.first() == Some(&win::ELEVATED)) => Ok(()),
        rest => {
            let folder = match rest {
                [_, ADD_FOLDER, folder] => Some((*folder).to_owned()),
                _ => None,
            };
            let rewind = Arc::new(Rewind::next_to_this_program());
            window::run(
                "Rewind".into(),
                Box::new(move |wake| {
                    let mut app = App::new(rewind, wake, Start::Home, None);
                    app.folder_to_add = folder;
                    app
                }),
            )
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report(&error.to_string());
            ExitCode::FAILURE
        }
    }
}

fn demo(state: &str, rest: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let Some((backend, start)) = demo::scene(state) else {
        return Err(format!("Unknown demo. Use one of: {}", demo::STATES.join(", ")).into());
    };
    let access = backend.access();
    let backend = Arc::new(backend);
    if let ["--picture", path, numbers @ ..] = rest {
        let number =
            |index: usize, default: f32| numbers.get(index).map_or(Ok(default), |n| n.parse());
        let mut app = App::new(backend, Arc::new(|| {}), start, access);
        let size = (number(0, 880.0)?, number(1, 580.0)?);
        window::save_picture(
            &mut app,
            path,
            size,
            number(2, 1.0)?,
            numbers.get(3).copied().unwrap_or_default(),
        )?;
        return Ok(());
    }
    let title = format!("Rewind (demo: {state})");
    window::run(
        title,
        Box::new(move |wake| App::new(backend, wake, start, access)),
    )
}

/// The window itself could not open, so say it another way.
#[cfg(windows)]
fn report(error: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Rewind")
        .set_description(format!("Rewind could not open.\n\n{error}"))
        .show();
}

#[cfg(not(windows))]
fn report(error: &str) {
    eprintln!("{error}");
}
