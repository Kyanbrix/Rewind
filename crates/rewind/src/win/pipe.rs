//! The local pipe that lets a standard account run owner commands through the service.

use super::execute;
use crate::password::Caller;
use crate::wire::{self, ANSWER_LIMIT, REQUEST_SIZE, Request};
use anyhow::{Context, Result, bail};
use rewind_core::status::Outcome;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree, S_OK, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    WinLocalSystemSid,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT, SetNamedPipeHandleState,
    WaitNamedPipeW,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Error, PCWSTR, w};

const NAME: PCWSTR = w!(r"\\.\pipe\RewindOwner");

/// Read and write data and attributes, read the owner, wait. Without the right to create another
/// instance (4), or a customer could answer in place of the service.
const CLIENT_RIGHTS: u32 = 0x0012_0183;
/// Owned by SYSTEM, which only SYSTEM can set up, and which clients check. People at the PC may
/// connect. Nobody may from the network.
const RIGHTS: PCWSTR = w!("O:SYG:SYD:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;0x120183;;;IU)");

/// This many clients can be slow at the same time before others have to wait.
const INSTANCES: u32 = 4;
/// The default of 1 MB is far more than these threads use.
const STACK: usize = 256 * 1024;
const PAUSE: Duration = Duration::from_secs(30);
const CLIENT_MS: u32 = 2_000;
/// How long a command waits for the boot rules.
const GETTING_READY: Duration = Duration::from_secs(20);
/// Commands can wait for each other and for the boot rules.
const ANSWER_MS: u32 = 180_000;
const CONNECT: Duration = Duration::from_secs(10);

/// Closed until the boot rules are done.
#[derive(Default)]
pub struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    pub fn open(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    fn wait(&self) -> bool {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let (open, _) = self
            .changed
            .wait_timeout_while(open, GETTING_READY, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
        *open
    }
}

struct Pipe {
    handle: OwnedHandle,
    event: OwnedHandle,
}

impl Pipe {
    fn new(handle: HANDLE) -> Result<Pipe> {
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let event = unsafe { CreateEventW(None, true, false, None) }?;
        let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
        Ok(Pipe { handle, event })
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    /// Runs one operation and gives up after `wait_ms`. Returns the number of bytes.
    fn timed(
        &self,
        wait_ms: u32,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> windows::core::Result<usize> {
        let event = HANDLE(self.event.as_raw_handle());
        let mut state = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let state = &raw mut state;
        match start(state) {
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                if unsafe { WaitForSingleObject(event, wait_ms) } != WAIT_OBJECT_0 {
                    // Fails when it finished just now, which is fine.
                    let _ = unsafe { CancelIoEx(self.raw(), Some(state)) };
                }
            }
            other => other?,
        }
        let mut count = 0;
        // Waits for a cancelled operation too: until then, Windows may still use the buffer.
        unsafe { GetOverlappedResult(self.raw(), state, &mut count, true) }?;
        Ok(count as usize)
    }

    /// Reads one message. One that does not fit is an error.
    fn read(&self, buffer: &mut [u8], wait_ms: u32) -> windows::core::Result<usize> {
        self.timed(wait_ms, |state| unsafe {
            ReadFile(self.raw(), Some(buffer), None, Some(state))
        })
    }

    fn write(&self, message: &[u8], wait_ms: u32) -> windows::core::Result<usize> {
        self.timed(wait_ms, |state| unsafe {
            WriteFile(self.raw(), Some(message), None, Some(state))
        })
    }
}

// ---------- service ----------

/// Starts answering in the background. The pipe itself is created before this returns, so that no
/// program of a customer can take its name first.
pub fn serve(gate: Arc<Gate>) {
    let mut first = listen(true);
    spawn(move || {
        let first = loop {
            match first {
                Ok(pipe) => break pipe,
                Err(_) => {
                    thread::sleep(PAUSE);
                    first = listen(true);
                }
            }
        };
        for _ in 1..INSTANCES {
            let gate = Arc::clone(&gate);
            if let Ok(pipe) = listen(false) {
                spawn(move || answer_all(&pipe, &gate));
            }
        }
        answer_all(&first, &gate);
    });
}

fn spawn(work: impl FnOnce() + Send + 'static) {
    // Windows is out of memory if this fails. The others go on.
    let _ = thread::Builder::new().stack_size(STACK).spawn(work);
}

fn listen(first: bool) -> Result<Pipe> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            RIGHTS,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }?;
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let handle = unsafe {
        CreateNamedPipeW(
            NAME,
            flags,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            INSTANCES,
            ANSWER_LIMIT as u32,
            REQUEST_SIZE as u32,
            0,
            Some(&security),
        )
    };
    let error = Error::from_thread();
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    if handle.is_invalid() {
        return Err(error).context("Could not create the pipe");
    }
    Pipe::new(handle)
}

fn answer_all(pipe: &Pipe, gate: &Gate) {
    loop {
        let connected = pipe.timed(INFINITE, |state| unsafe {
            ConnectNamedPipe(pipe.raw(), Some(state))
        });
        let code = connected.map_or_else(|e| e.code(), |_| S_OK);
        if code == S_OK || code == ERROR_PIPE_CONNECTED.to_hresult() {
            // A bug in one answer must not end the thread, because nothing starts it again.
            let _ = catch_unwind(AssertUnwindSafe(|| answer_one(pipe, gate)));
        } else if code != ERROR_NO_DATA.to_hresult() {
            // `ERROR_NO_DATA` is a client that left at once. This should not happen, and must not spin.
            thread::sleep(PAUSE);
        }
        // The same instance is used again, so the name is never free for others.
        let _ = unsafe { DisconnectNamedPipe(pipe.raw()) };
    }
}

/// Nothing is logged about bad messages, or a customer could fill the log.
fn answer_one(pipe: &Pipe, gate: &Gate) {
    let mut buffer = zeroize::Zeroizing::new([0u8; REQUEST_SIZE]);
    let Ok(count) = pipe.read(&mut *buffer, CLIENT_MS) else {
        return;
    };
    let outcome = match wire::decode(&buffer[..count]) {
        Ok(request) => answer(&request, gate),
        Err(e) => refused(format!("The Rewind service refused the message: {e}.")),
    };
    if pipe
        .write(&wire::encode_answer(&outcome), CLIENT_MS)
        .is_ok()
    {
        // Disconnecting throws away what the client has not read yet, so wait until it leaves.
        let _ = pipe.read(&mut [0], CLIENT_MS);
    }
}

fn answer(request: &Request, gate: &Gate) -> Outcome {
    if !gate.wait() {
        return refused("Rewind is getting ready. Try again in a minute.".into());
    }
    execute(
        &request.command,
        request.restart,
        &request.passwords,
        Caller::Pipe,
    )
    .unwrap_or_else(|e| refused(format!("{e:#}")))
}

fn refused(message: String) -> Outcome {
    Outcome {
        ok: false,
        message,
        will_restart: false,
    }
}

// ---------- client ----------

/// Lets the service do a command and returns its answer.
pub fn ask(request: &Request) -> Result<Outcome> {
    let message = wire::encode(request)?;
    let pipe = connect()?;
    check_owner(&pipe)?;
    pipe.write(&message, CLIENT_MS)
        .context("The Rewind service did not take the command. Nothing was changed")?;
    let mut answer = vec![0; ANSWER_LIMIT];
    let count = pipe.read(&mut answer, ANSWER_MS).context(
        "The Rewind service did not answer. Look at the state of this PC before trying again",
    )?;
    wire::decode_answer(&answer[..count])
}

fn connect() -> Result<Pipe> {
    let start = Instant::now();
    loop {
        let opened = unsafe {
            CreateFileW(
                NAME,
                CLIENT_RIGHTS,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                // The other side may see who we are, but cannot act as us.
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        match opened {
            Ok(handle) => {
                let pipe = Pipe::new(handle)?;
                unsafe {
                    SetNamedPipeHandleState(pipe.raw(), Some(&PIPE_READMODE_MESSAGE), None, None)
                }?;
                return Ok(pipe);
            }
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {
                bail!("The Rewind service is not running. Restart the PC and try again.")
            }
            Err(e) if e.code() != ERROR_PIPE_BUSY.to_hresult() => {
                return Err(e).context("Could not reach the Rewind service");
            }
            Err(_) if start.elapsed() > CONNECT => {
                bail!("The Rewind service is busy. Try again in a minute.")
            }
            Err(_) => {
                let _ = unsafe { WaitNamedPipeW(NAME, CLIENT_MS) };
            }
        }
    }
}

/// Refuses a pipe that another program made to collect the password. Only SYSTEM can make one
/// that SYSTEM owns.
fn check_owner(pipe: &Pipe) -> Result<()> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let result = unsafe {
        GetSecurityInfo(
            pipe.raw(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    let is_system =
        result == ERROR_SUCCESS && unsafe { IsWellKnownSid(owner, WinLocalSystemSid) }.as_bool();
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    if !is_system {
        bail!(
            "Another program pretends to be Rewind. The password was not sent. Restart the PC and try again."
        );
    }
    Ok(())
}
