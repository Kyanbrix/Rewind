use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ReleaseMutex, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::core::{PCWSTR, w};

const WAIT_MS: u32 = 30_000;
const COMMAND: PCWSTR = w!(r"Global\RewindCommand");
const COPY: PCWSTR = w!(r"Global\RewindCopy");

/// Held while anything of Rewind changes, so the boot service and a command never overlap.
/// Windows frees it when the program stops, however it stops.
pub struct Lock(HANDLE);

impl Lock {
    /// Makes sure that everything in this file exists until this program ends. Called by the
    /// service before customers sign in: if nobody had it open, a customer could create it and
    /// block every command.
    pub fn reserve() -> Result<()> {
        create(COMMAND)?;
        create(COPY)?;
        Signal::STOP_COPY.open()?;
        Signal::WORK.open().map(drop)
    }

    pub fn take() -> Result<Lock> {
        Self::wait(COMMAND)?.context(
            "Another Rewind command is still running. Nothing was changed. Try again in a minute.",
        )
    }

    /// Held by the one program that copies or deletes the files of a drive. That can take hours,
    /// so it does not hold the other lock.
    pub fn copy() -> Result<Lock> {
        Self::wait(COPY)?.context("The files of a drive are still being copied")
    }

    fn wait(name: PCWSTR) -> Result<Option<Lock>> {
        let handle = create(name)?;
        match unsafe { WaitForSingleObject(handle, WAIT_MS) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Lock(handle))),
            _ => {
                let _ = unsafe { CloseHandle(handle) };
                Ok(None)
            }
        }
    }
}

/// Created by an administrator or the system, so standard users cannot open it.
fn create(name: PCWSTR) -> Result<HANDLE> {
    unsafe { CreateMutexW(None, false, name) }.context("Could not check for another Rewind command")
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Tells another program of Rewind something.
pub struct Signal {
    name: PCWSTR,
    stays_on: bool,
}

impl Signal {
    /// A drive may need long work now. Ends one wait of the service.
    pub const WORK: Signal = Signal {
        name: w!(r"Global\RewindWork"),
        stays_on: false,
    };
    /// The running copy must stop.
    pub const STOP_COPY: Signal = Signal {
        name: w!(r"Global\RewindStopCopy"),
        stays_on: true,
    };

    fn open(&self) -> Result<HANDLE> {
        unsafe { CreateEventW(None, self.stays_on, false, self.name) }
            .context("Could not reach the other programs of Rewind")
    }

    fn with<T>(&self, action: impl FnOnce(HANDLE) -> windows::core::Result<T>) -> Result<T> {
        let handle = self.open()?;
        let result = action(handle);
        let _ = unsafe { CloseHandle(handle) };
        Ok(result?)
    }

    pub fn send(&self) -> Result<()> {
        self.with(|h| unsafe { SetEvent(h) })
    }

    pub fn clear(&self) -> Result<()> {
        self.with(|h| unsafe { ResetEvent(h) })
    }

    /// Uses no processor time.
    pub fn wait(&self) -> Result<()> {
        self.with(|h| {
            unsafe { WaitForSingleObject(h, u32::MAX) };
            Ok(())
        })
    }

    pub fn is_on(&self) -> bool {
        self.with(|h| Ok(unsafe { WaitForSingleObject(h, 0) } == WAIT_OBJECT_0))
            .unwrap_or(false)
    }
}
