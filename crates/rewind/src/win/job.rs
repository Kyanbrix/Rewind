//! Sees the work of a program that says nothing.

use crate::tool::Work;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION,
    JobObjectBasicAndIoAccountingInformation, QueryInformationJobObject,
};
use windows::core::{PCWSTR, Result};

/// Counts the programs that `child` starts too: DISM and PowerShell can leave the work to another.
pub fn work_of(child: &Child) -> impl FnMut() -> Option<Work> + use<> {
    let job = job_around(child).ok();
    move || work(job.as_ref()?).ok()
}

/// The job has no limits, so closing its handle does not stop the program.
fn job_around(child: &Child) -> Result<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()))?;
        Ok(owned)
    }
}

fn work(job: &OwnedHandle) -> Result<Work> {
    let mut info = JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION::default();
    unsafe {
        QueryInformationJobObject(
            Some(HANDLE(job.as_raw_handle())),
            JobObjectBasicAndIoAccountingInformation,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
            None,
        )?;
    }
    // In steps of 100 ns.
    let ticks = info.BasicInfo.TotalUserTime + info.BasicInfo.TotalKernelTime;
    Ok(Work {
        processor: Duration::from_nanos(ticks as u64 * 100),
        bytes: info.IoInfo.ReadTransferCount + info.IoInfo.WriteTransferCount,
    })
}

#[cfg(test)]
mod tests {
    use super::super::small::tests::only_this_test;
    use super::*;
    use crate::tool;
    use std::io::{ErrorKind, Write};
    use std::process::{Command, Output};
    use std::time::Instant;
    use std::{fs, io, thread};

    const KIND: &str = "REWIND_TEST_SILENT";
    const WORKS_FOR: Duration = Duration::from_secs(12);

    fn silent_program(kind: &str) -> Command {
        let mut command = only_this_test("win::job::tests::the_silent_program").unwrap();
        command.env(KIND, kind);
        command
    }

    #[test]
    #[ignore = "another test starts it"]
    fn the_silent_program() {
        let start = Instant::now();
        match std::env::var(KIND).unwrap_or_default().as_str() {
            "writes" => {
                let path = std::env::temp_dir().join(format!("rewind-{}", std::process::id()));
                let mut file = fs::File::create(&path).unwrap();
                while start.elapsed() < WORKS_FOR {
                    file.write_all(&[7; 512]).unwrap();
                    thread::sleep(Duration::from_millis(100));
                }
                drop(file);
                fs::remove_file(path).unwrap();
            }
            "calculates" => while start.elapsed() < WORKS_FOR {},
            "leaves it to another" => {
                assert!(silent_program("writes").output().unwrap().status.success());
            }
            "is stuck" => thread::sleep(Duration::from_secs(60)),
            _ => {}
        }
    }

    fn wait_for(kind: &str) -> (io::Result<Output>, Duration) {
        let start = Instant::now();
        let (pause, limit) = (Duration::from_secs(2), Duration::from_secs(5));
        let say = |state: &str| println!("{kind}: {state}");
        let result = tool::output(&mut silent_program(kind), pause, limit, work_of, say);
        (result, start.elapsed())
    }

    #[test]
    fn a_silent_program_that_works_is_not_stopped() {
        for kind in ["writes", "calculates", "leaves it to another"] {
            let (result, time) = wait_for(kind);
            let status = result.unwrap_or_else(|e| panic!("{kind}: {e}")).status;
            assert!(status.success() && time >= WORKS_FOR, "{kind}: {time:?}");
        }
    }

    #[test]
    fn a_program_that_is_stuck_is_stopped() {
        let (result, time) = wait_for("is stuck");
        let error = result.unwrap_err();
        println!("{error}");
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert!(time < Duration::from_secs(20), "{time:?}");
    }
}
