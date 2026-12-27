use super::security::with_rights;
use anyhow::{Context, Error, Result};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ReleaseMutex, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::core::{PCWSTR, w};

const WAIT_MS: u32 = 30_000;
const COMMAND: PCWSTR = w!(r"Global\RewindCommand");
const COPY: PCWSTR = w!(r"Global\RewindCopy");
/// Without this, what the service creates is closed to an administrator: SYSTEM gives others only
/// the right to look. `CreateMutexW` and `CreateEventW` ask for all rights, also of what exists.
const RIGHTS: PCWSTR = w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)");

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
            "Another Rewind command is still running. Nothing was changed. Try again in a minute. If this message comes back, restart the PC.",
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

/// Only the system and elevated administrators can open it.
fn create(name: PCWSTR) -> Result<HANDLE> {
    with_rights(RIGHTS, |rights| unsafe {
        CreateMutexW(Some(rights), false, name)
    })?
    .map_err(|e| explain(e, "Could not check for another Rewind command"))
}

fn explain(error: windows::core::Error, what: &'static str) -> Error {
    if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
        Error::msg(
            "Another program keeps Rewind from doing this. Nothing was changed. Restart the PC and try again.",
        )
    } else {
        Error::from(error).context(what)
    }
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
        with_rights(RIGHTS, |rights| unsafe {
            CreateEventW(Some(rights), self.stays_on, false, self.name)
        })?
        .map_err(|e| explain(e, "Could not reach the other programs of Rewind"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
    use windows::core::PWSTR;

    fn rights_of(object: HANDLE) -> String {
        let (what, mut found) = (DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR::default());
        let mut text = PWSTR::null();
        unsafe {
            GetSecurityInfo(
                object,
                SE_KERNEL_OBJECT,
                what,
                None,
                None,
                None,
                None,
                Some(&mut found),
            )
            .ok()
            .unwrap();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                found,
                SDDL_REVISION_1,
                what,
                &mut text,
                None,
            )
            .unwrap();
            let out = text.to_string().unwrap();
            LocalFree(Some(HLOCAL(text.0.cast())));
            LocalFree(Some(HLOCAL(found.0)));
            out
        }
    }

    /// An account without elevation has "Administrators" only to be refused, so it gets nothing.
    #[test]
    fn only_the_system_and_administrators_may_use_it() {
        const TEST: Signal = Signal {
            name: w!(r"Global\RewindTestSignal"),
            stays_on: false,
        };
        for object in [
            create(w!(r"Global\RewindTestLock")).unwrap(),
            TEST.open().unwrap(),
        ] {
            let rights = rights_of(object);
            unsafe { CloseHandle(object) }.unwrap();
            println!("{rights}");
            assert_eq!(rights.matches("(A;;").count(), 2, "{rights}");
            assert_eq!(rights.matches('(').count(), 2, "{rights}");
            assert!(
                rights.contains(";;;SY)") && rights.contains(";;;BA)"),
                "{rights}"
            );
        }
    }

    /// In a running session, these are the ones that the service made.
    #[test]
    fn this_account_can_use_what_the_service_made() {
        drop(Lock::take().unwrap());
        for signal in [Signal::WORK, Signal::STOP_COPY] {
            unsafe { CloseHandle(signal.open().unwrap()) }.unwrap();
        }
        unsafe { CloseHandle(create(COPY).unwrap()) }.unwrap();
    }

    #[test]
    fn a_lock_that_is_closed_to_everybody_gives_advice() {
        let name = w!(r"Global\RewindTestClosed");
        let closed = with_rights(w!("D:P"), |rights| unsafe {
            CreateMutexW(Some(rights), false, name)
        });
        let closed = closed.unwrap().unwrap();
        let error = format!("{:#}", create(name).unwrap_err());
        unsafe { CloseHandle(closed) }.unwrap();
        assert!(error.contains("Restart the PC and try again"), "{error}");
    }
}
