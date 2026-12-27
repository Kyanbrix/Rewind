//! Finds out when closing a disk takes 3 minutes, as it often does on Windows 10 19045.

use super::super::setup::{HIVES, with_hive};
use super::super::small::tests::{as_setup_makes_it, only_this_test};
use super::super::system_command;
use super::*;
use crate::tool;
use std::os::windows::io::AsRawHandle;
use std::time::Instant;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME};

#[derive(Default)]
struct Way {
    name: &'static str,
    /// Gets another signature and goes online. Otherwise it stays as Windows opens it.
    changed: bool,
    /// Loads the registry file in it and checks its files.
    used: bool,
    /// Seconds after that, before anything ends.
    wait: u64,
    /// Waits until nobody else has a file in it open.
    lock: bool,
    /// Seconds between the dismount and closing the disk.
    wait_dismounted: u64,
}

/// What `change_twin` does.
const NOW: Way = Way {
    name: "as now",
    changed: true,
    used: true,
    wait: 0,
    lock: false,
    wait_dismounted: 0,
};

const WAYS: [Way; 8] = [
    NOW,
    Way {
        name: "files not used",
        used: false,
        ..NOW
    },
    Way {
        name: "wait 5 s",
        wait: 5,
        ..NOW
    },
    Way {
        name: "wait 15 s",
        wait: 15,
        ..NOW
    },
    Way {
        name: "wait 30 s",
        wait: 30,
        ..NOW
    },
    Way {
        name: "wait 15 s after the dismount",
        wait_dismounted: 15,
        ..NOW
    },
    Way {
        name: "locked first",
        lock: true,
        ..NOW
    },
    Way {
        name: "opened and closed, never changed",
        changed: false,
        used: false,
        ..NOW
    },
];

/// Returns what it found out.
fn go(way: &Way, file: &Path) -> Result<String> {
    let mut found = String::new();
    let disk = Mounted {
        handle: open(file, VIRTUAL_DISK_ACCESS_ATTACH_RW)?,
        file: Some(file.into()),
        volume: String::new(),
    };
    let start = Instant::now();
    let number = disk.connect(ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER)?;
    if way.changed {
        let own = disk::signature(number)?;
        // Not the same for all, because a disk that is still closing keeps it.
        disk::use_signature(number, own ^ std::process::id())?;
        let volume = find_volume(number)?;
        if way.used {
            let hive = format!(r"{volume}Windows\System32\config\SYSTEM");
            with_hive(HIVES[0], &hive, |_| Ok(()))?;
            native("chkdsk.exe", &[volume.trim_end_matches('\\')])?;
        }
        thread::sleep(Duration::from_secs(way.wait));
        files::flush_device(volume.trim_end_matches('\\'))?;
        if way.lock {
            found = lock_and_dismount(&volume)?;
        } else {
            disk::dismount(&volume)?;
        }
        thread::sleep(Duration::from_secs(way.wait_dismounted));
    }
    let open = start.elapsed().as_secs_f32();
    let start = Instant::now();
    drop(disk);
    wait_until_closed(file)?;
    let close = start.elapsed().as_secs_f32();
    let word = if close > 10.0 { "SLOW" } else { "OK" };
    Ok(format!(
        "{word}, closed in {close:.1} s after {open:.1} s. {found}"
    ))
}

fn lock_and_dismount(volume: &str) -> Result<String> {
    let device = disk::device(volume, true)?;
    let handle = HANDLE(device.as_raw_handle());
    let mut count = 0;
    let mut send =
        |code| unsafe { DeviceIoControl(handle, code, None, 0, None, 0, Some(&mut count), None) };
    let start = Instant::now();
    let mut tries = 0;
    let end = loop {
        tries += 1;
        match send(FSCTL_LOCK_VOLUME) {
            Ok(()) => break "locked".to_string(),
            Err(e) if start.elapsed() > Duration::from_secs(30) => {
                break format!("not locked, {e}");
            }
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    };
    let time = start.elapsed().as_secs_f32();
    send(FSCTL_DISMOUNT_VOLUME).context("Could not end the use of the disk")?;
    Ok(format!("Try {tries}, {time:.1} s: {end}"))
}

const WAY: &str = "REWIND_TEST_WAY";
const FILE: &str = "REWIND_TEST_FILE";

#[test]
#[ignore = "only started by another test"]
fn one_way() {
    let (Ok(way), Some(file)) = (std::env::var(WAY), std::env::var_os(FILE)) else {
        return;
    };
    let result = go(&WAYS[way.parse::<usize>().unwrap()], Path::new(&file));
    match &result {
        Ok(text) => eprintln!("{text}"),
        Err(e) => eprintln!("ERROR {e:#}"),
    }
    std::process::exit(result.is_err().into());
}

/// One after the other, because a disk that is still closing could disturb the next one.
#[test]
#[ignore = "takes up to 45 minutes"]
fn when_is_closing_slow() {
    const ROUNDS: usize = 5;
    let start = Instant::now();
    let folder = std::env::temp_dir().join(format!("rewind-closing-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let file = |name: &str| folder.join(format!("{name}.vhdx"));
    let (layer, plain, running) = (file("layer"), file("plain"), file("running"));
    as_setup_makes_it(&layer, &folder);
    create_child(&plain, &layer).unwrap();
    copy_child(&plain, &running, &layer).unwrap();
    let twin = Mounted::open(&running).unwrap();

    let mut results = WAYS.map(|_| (0, 0));
    'all: for round in 1..=ROUNDS {
        for (n, way) in WAYS.iter().enumerate() {
            if start.elapsed() > Duration::from_secs(40 * 60) {
                println!("Stopped, because it takes too long");
                break 'all;
            }
            let copy = file(&format!("way-{round}-{}", n + 1));
            copy_child(&plain, &copy, &layer).unwrap();
            let mut program = only_this_test("win::vhd::closing::one_way").unwrap();
            program.env(WAY, n.to_string()).env(FILE, &copy);
            let limit = Duration::from_secs(5 * 60);
            let text = match tool::output(&mut program, limit * 2, limit, tool::only_output, |_| {})
            {
                Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
                Err(e) => format!("NOT CLOSED. {e}"),
            };
            results[n].1 += 1;
            results[n].0 += usize::from(text.starts_with("OK"));
            let time = start.elapsed().as_secs();
            println!("{time} s, round {round}, {}: {text}", way.name);
            let _ = files::delete(&copy);
        }
    }
    for (way, (quick, all)) in WAYS.iter().zip(results) {
        println!("RESULT {}: {quick} of {all} quick", way.name);
    }
    drop(twin);
    let _ = system_command("cmd.exe")
        .args(["/c", "rd", "/s", "/q"])
        .arg(&folder)
        .output();
    println!("Files that are still there: {}", folder.exists());
}
