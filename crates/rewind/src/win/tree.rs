//! Makes one folder tree equal to another: names, contents, streams, rights, times and links.
//! Can be stopped at any point and called again: a finished file is recognised by its times,
//! which are set last, after its contents were read back and compared.

use super::lock::Signal;
use super::security::with_rights;
use crate::rights;
use anyhow::{Context, Result, bail, ensure};
use blake2::{Blake2b512, Digest};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString, c_void};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_FILES, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, GetLastError,
    HANDLE, HLOCAL, LUID, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION,
    GetKernelObjectSecurity, LABEL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES,
    LookupPrivilegeValueW, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, SE_PRIVILEGE_ENABLED, SetKernelObjectSecurity, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES,
};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::FSCTL_SET_COMPRESSION;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const ACCESS_SYSTEM_SECURITY: u32 = 0x0100_0000;
/// Read only, hidden, system, archive, normal, temporary, offline, not indexed.
const SETTABLE: u32 = 0x31a7;
const BUFFER: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    attributes: u32,
    size: u64,
    created: i64,
    written: i64,
    changed: i64,
    id: u64,
    names: u32,
}

/// Id, size and times. A new file never gets the id of a deleted one on NTFS, so an equal mark
/// means the same file with the same contents.
type Mark = [u64; 4];

impl Entry {
    fn has(&self, attribute: FILE_FLAGS_AND_ATTRIBUTES) -> bool {
        self.attributes & attribute.0 != 0
    }
    fn is_link(&self) -> bool {
        self.has(FILE_ATTRIBUTE_REPARSE_POINT)
    }
    /// A real folder, and not a link to one.
    fn is_folder(&self) -> bool {
        self.has(FILE_ATTRIBUTE_DIRECTORY) && !self.is_link()
    }
    fn is_copy_of(&self, other: &Entry) -> bool {
        (self.size, self.written, self.changed) == (other.size, other.written, other.changed)
            && self.is_folder() == other.is_folder()
            && self.is_link() == other.is_link()
    }
    fn mark(&self) -> Mark {
        [self.id, self.size, self.written as u64, self.changed as u64]
    }
}

/// Administrators have these rights, but Windows leaves them switched off. With them, files are
/// readable and writable whatever their own rights say.
pub fn use_backup_rights() -> Result<()> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) }?;
    let result = [
        w!("SeBackupPrivilege"),
        w!("SeRestorePrivilege"),
        w!("SeSecurityPrivilege"),
    ]
    .into_iter()
    .try_for_each(|name| enable(token, name));
    let _ = unsafe { CloseHandle(token) };
    result.context("Windows did not give the right to copy all files")
}

fn enable(token: HANDLE, name: PCWSTR) -> Result<()> {
    let mut id = LUID::default();
    unsafe { LookupPrivilegeValueW(None, name, &mut id) }?;
    let wanted = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: id,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    unsafe { AdjustTokenPrivileges(token, false, Some(&wanted), 0, None, None) }?;
    // It also succeeds without doing it, when the account does not have the right.
    ensure!(
        unsafe { GetLastError() } == ERROR_SUCCESS,
        "This account may not do it"
    );
    Ok(())
}

/// Opens a file or folder itself, never what a link shows.
fn open(path: &Path, access: u32, how: FILE_CREATION_DISPOSITION) -> windows::core::Result<File> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let handle =
        unsafe { CreateFileW(&HSTRING::from(path), access, share, None, how, flags, None) }?;
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

fn raw(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

pub fn get<T: Default>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> Result<T> {
    let mut info = T::default();
    let size = size_of::<T>() as u32;
    unsafe { GetFileInformationByHandleEx(raw(file), class, (&raw mut info).cast(), size) }?;
    Ok(info)
}

fn set<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, info: &T) -> Result<()> {
    let size = size_of::<T>() as u32;
    unsafe { SetFileInformationByHandle(raw(file), class, ptr::from_ref(info).cast(), size) }?;
    Ok(())
}

/// What an open file is now. A list of names can be behind for a file with several names.
fn entry_of(file: &File) -> Result<Entry> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(raw(file), &mut info) }?;
    let times: FILE_BASIC_INFO = get(file, FileBasicInfo)?;
    let whole = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let folder = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    Ok(Entry {
        attributes: info.dwFileAttributes,
        size: if folder {
            0
        } else {
            whole(info.nFileSizeHigh, info.nFileSizeLow)
        },
        created: times.CreationTime,
        written: times.LastWriteTime,
        changed: times.ChangeTime,
        id: whole(info.nFileIndexHigh, info.nFileIndexLow),
        names: info.nNumberOfLinks,
    })
}

/// Creates a folder that only administrators and SYSTEM can use. Returns false if there is one
/// that somebody else made.
pub fn make_private(path: &Path) -> Result<bool> {
    const RIGHTS: PCWSTR = w!("O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    if path.symlink_metadata().is_err() {
        with_rights(RIGHTS, |attributes| unsafe {
            CreateDirectoryW(&HSTRING::from(path), Some(attributes))
        })?
        .with_context(|| format!("Could not create {}", path.display()))?;
    }
    let folder = open(path, GENERIC_READ.0, OPEN_EXISTING)?;
    let rights = rights_in(&folder)?;
    let ours = ["O:BA", "O:SY"]
        .iter()
        .any(|owner| rights.starts_with(owner))
        && rights.ends_with("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    Ok(ours && entry_of(&folder)?.is_folder())
}

/// The names in a folder.
fn list(path: &Path) -> Result<BTreeMap<OsString, Entry>> {
    let folder = open(path, GENERIC_READ.0, OPEN_EXISTING)
        .with_context(|| format!("Could not open {}", path.display()))?;
    let mut out = BTreeMap::new();
    let mut lower = HashSet::new();
    // The entries need an alignment of 8.
    let mut buffer = vec![0u64; 8 * 1024];
    loop {
        let size = (buffer.len() * 8) as u32;
        let place = buffer.as_mut_ptr().cast();
        let class = FileIdBothDirectoryInfo;
        match unsafe { GetFileInformationByHandleEx(raw(&folder), class, place, size) } {
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(out),
            other => other.with_context(|| format!("Could not list {}", path.display()))?,
        }
        let mut at = buffer.as_ptr().cast::<u8>();
        loop {
            let info = at.cast::<FILE_ID_BOTH_DIR_INFO>();
            // Safety: Windows filled the buffer with entries that each point to the next one.
            let (entry, name, next) = unsafe {
                let name = std::slice::from_raw_parts(
                    (&raw const (*info).FileName).cast::<u16>(),
                    (*info).FileNameLength as usize / 2,
                );
                let folder = (*info).FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
                let entry = Entry {
                    attributes: (*info).FileAttributes,
                    size: if folder { 0 } else { (*info).EndOfFile as u64 },
                    created: (*info).CreationTime,
                    written: (*info).LastWriteTime,
                    changed: (*info).ChangeTime,
                    id: (*info).FileId as u64,
                    names: 0,
                };
                (entry, OsString::from_wide(name), (*info).NextEntryOffset)
            };
            if name != "." && name != ".." {
                ensure!(
                    lower.insert(name.to_string_lossy().to_lowercase()),
                    "Two names in {} differ only in upper and lower case: {}",
                    path.display(),
                    name.display()
                );
                out.insert(name, entry);
            }
            if next == 0 {
                break;
            }
            at = unsafe { at.add(next as usize) };
        }
    }
}

/// Reads or writes a file as the streams that `BackupRead` makes of it.
struct Backup<'a> {
    file: &'a File,
    context: *mut c_void,
    write: bool,
}

impl<'a> Backup<'a> {
    fn new(file: &'a File, write: bool) -> Self {
        Backup {
            file,
            context: ptr::null_mut(),
            write,
        }
    }

    /// Fills the buffer, or less at the end.
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let mut filled = 0;
        while filled < buffer.len() {
            let mut count = 0;
            let (rest, context) = (&mut buffer[filled..], &mut self.context);
            unsafe { BackupRead(raw(self.file), rest, &mut count, false, true, context) }?;
            if count == 0 {
                break;
            }
            filled += count as usize;
        }
        Ok(filled)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let mut count = 0;
        let context = &mut self.context;
        unsafe { BackupWrite(raw(self.file), bytes, &mut count, false, true, context) }?;
        ensure!(count as usize == bytes.len(), "The disk took only a part");
        Ok(())
    }
}

impl Drop for Backup<'_> {
    fn drop(&mut self) {
        let (mut count, context) = (0, &mut self.context);
        if context.is_null() {
            return;
        }
        let _ = if self.write {
            unsafe { BackupWrite(raw(self.file), &[], &mut count, true, true, context) }
        } else {
            unsafe { BackupRead(raw(self.file), &mut [], &mut count, true, true, context) }
        };
    }
}

/// Reads all streams, writes them to `to` if given, and returns a digest of the contents.
fn streams(from: &File, to: Option<&File>, buffer: &mut [u8]) -> Result<Vec<u8>> {
    let mut input = Backup::new(from, false);
    let mut output = to.map(|f| Backup::new(f, true));
    let mut digest = Blake2b512::new();
    loop {
        // WIN32_STREAM_ID: kind, attributes, size (64 bits), length of the name.
        let mut header = [0u8; 20];
        match input.read(&mut header)? {
            0 => return Ok(digest.finalize().to_vec()),
            20 => {}
            _ => bail!("Windows returned half a stream header"),
        }
        let number = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        let kind = WIN_STREAM_ID(number(0));
        let mut left = u64::from(number(8)) | u64::from(number(12)) << 32;
        let mut name = vec![0; number(16) as usize];
        ensure!(input.read(&mut name)? == name.len(), "A stream name is cut");
        // Ids and transaction data belong to the old volume. The caller makes the links.
        let keep = ![BACKUP_LINK, BACKUP_OBJECT_ID, BACKUP_TXFS_DATA].contains(&kind);
        // Windows may store the same rights in other words. `rights` compares them.
        let counts = keep && kind != BACKUP_SECURITY_DATA;
        let mut output = output.as_mut().filter(|_| keep);
        let mut pass = |bytes: &[u8]| -> Result<()> {
            if counts {
                digest.update(bytes);
            }
            match &mut output {
                Some(output) if !bytes.is_empty() => output.write(bytes),
                _ => Ok(()),
            }
        };
        pass(&header)?;
        pass(&name)?;
        while left > 0 {
            let part = left.min(buffer.len() as u64) as usize;
            ensure!(input.read(&mut buffer[..part])? == part, "A stream is cut");
            ensure!(!Signal::STOP_COPY.is_on(), "The copy was cancelled");
            pass(&buffer[..part])?;
            left -= part as u64;
        }
    }
}

/// For files with holes. Volumes may store the holes differently, so `streams` could differ.
fn plain_digest(path: &Path, buffer: &mut [u8]) -> Result<Vec<u8>> {
    let mut file = open(path, GENERIC_READ.0, OPEN_EXISTING)?;
    let mut digest = Blake2b512::new();
    loop {
        match file.read(buffer)? {
            0 => return Ok(digest.finalize().to_vec()),
            count => digest.update(&buffer[..count]),
        }
    }
}

/// Owner and rights as text.
fn rights_in(file: &File) -> Result<String> {
    security(file, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION)
}

/// What is stored in the file. `GetSecurityInfo` would compare it with the folder above, and tell
/// other rights after that folder changed. Windows wants an alignment of 4.
fn descriptor(file: &File, what: OBJECT_SECURITY_INFORMATION) -> Result<Vec<u32>> {
    let mut size = 0;
    // Fails, and tells the size.
    let _ = unsafe { GetKernelObjectSecurity(raw(file), what.0, None, 0, &mut size) };
    let mut out = vec![0u32; size.div_ceil(4).max(1) as usize];
    let place = PSECURITY_DESCRIPTOR(out.as_mut_ptr().cast());
    unsafe { GetKernelObjectSecurity(raw(file), what.0, Some(place), size, &mut size) }?;
    Ok(out)
}

fn security(file: &File, what: OBJECT_SECURITY_INFORMATION) -> Result<String> {
    let mut found = descriptor(file, what)?;
    let mut text = PWSTR::null();
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            PSECURITY_DESCRIPTOR(found.as_mut_ptr().cast()),
            SDDL_REVISION_1,
            what,
            &mut text,
            None,
        )?;
        let out = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(rights::plain(&out?))
    }
}

/// What makes up the rights of a file. The label is its integrity level.
const RIGHTS: OBJECT_SECURITY_INFORMATION = OBJECT_SECURITY_INFORMATION(
    OWNER_SECURITY_INFORMATION.0
        | GROUP_SECURITY_INFORMATION.0
        | DACL_SECURITY_INFORMATION.0
        | LABEL_SECURITY_INFORMATION.0,
);

/// Gives `to` the owner and rights of `from`, reads them back, and changes nothing in it. A link
/// itself is changed, not what it shows. Needs `use_backup_rights`, because Windows itself owns the
/// root of its drive.
pub fn copy_rights(from: &Path, to: &Path) -> Result<()> {
    let show = || {
        format!(
            "Could not copy the rights of {} to {}",
            from.display(),
            to.display()
        )
    };
    let source = open(from, READ_CONTROL.0, OPEN_EXISTING).with_context(show)?;
    let access = READ_CONTROL | WRITE_DAC | WRITE_OWNER;
    let target = open(to, access.0, OPEN_EXISTING).with_context(show)?;
    // Without a label, Windows would write an empty list.
    let has_label = |path| rights_of(path).map(|text| rights::has_label(&text));
    let mut what = RIGHTS;
    if !has_label(from)? && !has_label(to)? {
        what.0 &= !LABEL_SECURITY_INFORMATION.0;
    }
    let mut found = descriptor(&source, what).with_context(show)?;
    let found = PSECURITY_DESCRIPTOR(found.as_mut_ptr().cast());
    unsafe { SetKernelObjectSecurity(raw(&target), what, found) }.with_context(show)?;
    let name = to.display().to_string();
    rights::check(&name, &rights_of(to)?, &rights_of(from)?)
}

/// Whether a folder is protected from the one above it is left out: Windows may drop that.
pub fn rights_of(path: &Path) -> Result<String> {
    let show = || format!("Could not read the rights of {}", path.display());
    let file = open(path, READ_CONTROL.0, OPEN_EXISTING).with_context(show)?;
    Ok(security(&file, RIGHTS)
        .with_context(show)?
        .replace("D:P", "D:"))
}

/// Without "archive" and "normal", which mean nothing here.
const KEPT: u32 = SETTABLE & !(FILE_ATTRIBUTE_ARCHIVE.0 | FILE_ATTRIBUTE_NORMAL.0);

pub fn attributes_of(path: &Path) -> Result<u32> {
    let show = || format!("Could not read the attributes of {}", path.display());
    let file = open(path, FILE_READ_ATTRIBUTES.0, OPEN_EXISTING).with_context(show)?;
    let info: FILE_BASIC_INFO = get(&file, FileBasicInfo).with_context(show)?;
    Ok(info.FileAttributes & KEPT)
}

pub fn set_attributes(path: &Path, attributes: u32) -> Result<()> {
    let show = || format!("Could not change the attributes of {}", path.display());
    let file = open(path, FILE_WRITE_ATTRIBUTES.0, OPEN_EXISTING).with_context(show)?;
    // Times that are 0 stay as they are.
    let info = FILE_BASIC_INFO {
        FileAttributes: match attributes {
            0 => FILE_ATTRIBUTE_NORMAL.0,
            some => some,
        },
        ..Default::default()
    };
    set(&file, FileBasicInfo, &info).with_context(show)
}

/// Makes the root of a volume like another one, apart from what is in it.
pub fn copy_root(from: &Path, to: &Path) -> Result<()> {
    copy_rights(from, to)?;
    let wanted = attributes_of(from)?;
    if attributes_of(to)? != wanted {
        set_attributes(to, wanted)?;
    }
    let now = attributes_of(to)?;
    ensure!(
        now == wanted,
        "{} has the attributes {now:#x} and not {wanted:#x}",
        to.display()
    );
    Ok(())
}

/// What a copy can lose without a message.
#[derive(Debug, PartialEq)]
struct Look {
    rights: String,
    attributes: u32,
    link: Option<PathBuf>,
    short_name: String,
}

fn look(path: &Path) -> Result<Look> {
    let mut found = WIN32_FIND_DATAW::default();
    unsafe {
        let search = FindFirstFileW(&HSTRING::from(path), &mut found)?;
        let _ = FindClose(search);
    }
    let short = &found.cAlternateFileName;
    let end = short.iter().position(|&c| c == 0).unwrap_or(short.len());
    let is_link = found.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
    Ok(Look {
        rights: rights_of(path)?,
        attributes: found.dwFileAttributes & KEPT,
        // Other kinds, such as OneDrive files, have no target.
        link: is_link.then(|| fs::read_link(path).unwrap_or_default()),
        short_name: String::from_utf16_lossy(&short[..end]),
    })
}

/// Compares some names in two folders, and says what is not the same.
pub fn differences(original: &Path, copy: &Path, names: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for name in names {
        // Not on every PC.
        if original.join(name).symlink_metadata().is_err() {
            continue;
        }
        let show = name.display();
        match (look(&original.join(name)), look(&copy.join(name))) {
            (Ok(old), Ok(new)) if old != new => {
                out.push(format!("{show} is {new:?}, and the original is {old:?}"))
            }
            (Ok(_), Ok(_)) => {}
            (Err(e), _) => out.push(format!("{show} cannot be read in the original: {e:#}")),
            (_, Err(e)) => out.push(format!("{show} cannot be read in the copy: {e:#}")),
        }
    }
    out
}

/// Setting the times is the last step for every file: they say that it is finished.
fn set_times(path: &Path, entry: &Entry) -> Result<()> {
    let file = open(path, FILE_WRITE_ATTRIBUTES.0, OPEN_EXISTING)?;
    let attributes = match entry.attributes & SETTABLE {
        0 => FILE_ATTRIBUTE_NORMAL.0,
        some => some,
    };
    let info = FILE_BASIC_INFO {
        CreationTime: entry.created,
        LastAccessTime: entry.written,
        LastWriteTime: entry.written,
        ChangeTime: entry.changed,
        FileAttributes: attributes,
    };
    set(&file, FileBasicInfo, &info)
}

/// Deletes exactly the file that is open, whatever its path shows by now.
fn delete_open(file: File) -> Result<()> {
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
            FILE_DISPOSITION_FLAG_DELETE.0
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
        ),
    };
    set(&file, FileDispositionInfoEx, &info)
}

fn open_to_delete(path: &Path) -> windows::core::Result<File> {
    open(path, DELETE.0 | FILE_READ_ATTRIBUTES.0, OPEN_EXISTING)
}

/// Deletes a file, link or folder with everything in it. Never follows a link.
pub fn remove(path: &Path) -> Result<()> {
    let show = || format!("Could not delete {}", path.display());
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound) {
        return Ok(());
    }
    let file = open_to_delete(path).with_context(show)?;
    if entry_of(&file)?.is_folder() {
        for name in list(path)?.keys() {
            remove(&path.join(name))?;
        }
    }
    delete_open(file).with_context(show)
}

/// Whether a link shows a whole volume, `\\?\Volume{...}\`, and not a folder on it.
fn is_volume_root(target: &Path) -> bool {
    let text = target.to_string_lossy();
    text.contains("Volume{") && text.trim_end_matches('\\').ends_with('}')
}

/// Folders and files in the root of a volume that belong to Windows or to Rewind.
fn is_skipped(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_lowercase();
    [
        "rewind",
        "system volume information",
        "pagefile.sys",
        "swapfile.sys",
        "hiberfil.sys",
    ]
    .contains(&name.as_str())
}

/// Names in a folder, without the skipped ones if it is the root of a volume.
fn list_own(path: &Path, is_volume: bool) -> Result<BTreeMap<OsString, Entry>> {
    let mut names = list(path)?;
    if is_volume {
        names.retain(|name, _| !is_skipped(name));
    }
    Ok(names)
}

struct Copier<'a> {
    /// Opens every file. Without it, files that look the same in a list of names are skipped.
    thorough: bool,
    marks: Option<&'a mut dyn Write>,
    buffer: Vec<u8>,
    /// Files with several names, by id: the first copy, names found, names expected.
    several: HashMap<u64, (PathBuf, u32, u32)>,
    bytes: u64,
}

/// Makes the folder `to` equal to `from`. `is_volume` if both are the root of a volume.
/// Writes a mark for every file in `from`, for `delete_marked`. Returns the bytes in `from`.
/// Nothing may change `from` meanwhile.
pub fn copy(
    from: &Path,
    to: &Path,
    is_volume: bool,
    thorough: bool,
    marks: Option<&mut dyn Write>,
) -> Result<u64> {
    let mut copier = Copier {
        thorough,
        marks,
        buffer: vec![0; BUFFER],
        several: HashMap::new(),
        bytes: 0,
    };
    copier.folder(from, to, is_volume)?;
    let top = entry_of(&open(from, GENERIC_READ.0, OPEN_EXISTING)?)?;
    copier.contents(from, to, &top)?;
    copy_root(from, to)?;
    for (path, found, expected) in copier.several.values() {
        ensure!(
            found == expected,
            "{} has another name (a hard link) that was not copied with it",
            path.display()
        );
    }
    Ok(copier.bytes)
}

impl Copier<'_> {
    fn folder(&mut self, from: &Path, to: &Path, is_volume: bool) -> Result<()> {
        let mut old = list_own(to, is_volume)?;
        for (name, entry) in list_own(from, is_volume)? {
            let (source, target) = (from.join(&name), to.join(&name));
            self.entry(&source, &target, &entry, old.remove(&name))
                .with_context(|| format!("Could not copy {}", source.display()))?;
        }
        old.keys().try_for_each(|name| remove(&to.join(name)))
    }

    fn entry(&mut self, from: &Path, to: &Path, entry: &Entry, old: Option<Entry>) -> Result<()> {
        ensure!(!Signal::STOP_COPY.is_on(), "The copy was cancelled");
        // Another disk can be mounted in a folder. Its files are not part of this one.
        let mounted = entry.is_link()
            && entry.has(FILE_ATTRIBUTE_DIRECTORY)
            && fs::read_link(from).is_ok_and(|t| is_volume_root(&t));
        let done = old.is_some_and(|old| old.is_copy_of(entry));
        if entry.is_folder() || mounted {
            if !old.is_some_and(|old| old.is_folder()) {
                remove(to)?;
                fs::create_dir(to)?;
            }
            if mounted {
                return Ok(());
            }
            self.folder(from, to, false)?;
            if !done || self.thorough {
                self.contents(from, to, entry)?;
            }
            // Changing the files in it changed its times.
            return set_times(to, entry);
        }

        if done && !self.thorough {
            return self.finish(entry);
        }
        let now = entry_of(&open(from, GENERIC_READ.0, OPEN_EXISTING)?)?;
        if now.names > 1 {
            if let Some((first, found, _)) = self.several.get_mut(&now.id) {
                *found += 1;
                let first = first.clone();
                if !is_same_file(&first, to) {
                    remove(to)?;
                    let (new, first) = (HSTRING::from(to), HSTRING::from(first.as_path()));
                    unsafe { CreateHardLinkW(&new, &first, None) }?;
                    set_times(to, &now)?;
                }
                return self.mark(&now);
            }
            let first = (to.to_path_buf(), 1, now.names);
            self.several.insert(now.id, first);
        }
        if !old.is_some_and(|old| old.is_copy_of(&now)) {
            remove(to)?;
            self.contents(from, to, &now)?;
            set_times(to, &now)?;
        }
        self.finish(&now)
    }

    fn finish(&mut self, entry: &Entry) -> Result<()> {
        self.bytes += entry.size;
        self.mark(entry)
    }

    fn mark(&mut self, entry: &Entry) -> Result<()> {
        if let Some(marks) = &mut self.marks {
            for part in entry.mark() {
                marks.write_all(&part.to_le_bytes())?;
            }
        }
        Ok(())
    }

    /// Copies what is inside one file, link or folder, with its rights, and reads it back.
    fn contents(&mut self, from: &Path, to: &Path, entry: &Entry) -> Result<()> {
        if entry.has(FILE_ATTRIBUTE_ENCRYPTED) {
            bail!("It is encrypted by Windows. Turn that off in its properties first.");
        }
        if entry.has(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) || entry.has(FILE_ATTRIBUTE_OFFLINE) {
            bail!("It is only online, for example in OneDrive. Download or remove it first.");
        }
        let read = GENERIC_READ.0 | ACCESS_SYSTEM_SECURITY;
        let write = read | GENERIC_WRITE.0 | WRITE_DAC.0 | WRITE_OWNER.0;
        let source = open(from, read, OPEN_EXISTING)?;
        let is_directory = entry.has(FILE_ATTRIBUTE_DIRECTORY);
        if is_directory && entry.is_link() {
            fs::create_dir(to)?;
        }
        let target = open(
            to,
            write,
            if is_directory {
                OPEN_EXISTING
            } else {
                CREATE_NEW
            },
        )?;
        if entry.has(FILE_ATTRIBUTE_COMPRESSED) {
            compress(&target)?;
        }
        let copied = streams(&source, Some(&target), &mut self.buffer)?;
        if !is_directory {
            target.sync_all()?;
        }
        drop(target);

        let target = open(to, read, OPEN_EXISTING)?;
        let same = if entry.has(FILE_ATTRIBUTE_SPARSE_FILE) && !entry.is_link() {
            plain_digest(from, &mut self.buffer)? == plain_digest(to, &mut self.buffer)?
        } else {
            copied == streams(&target, None, &mut self.buffer)?
        };
        ensure!(same, "The copy is not the same as the original");
        let same = rights_in(&source)? == rights_in(&target)?;
        ensure!(same, "The rights of the copy are not the same");
        Ok(())
    }
}

fn compress(file: &File) -> Result<()> {
    let format = 1u16; // COMPRESSION_FORMAT_DEFAULT
    let input = Some((&raw const format).cast());
    let mut count = 0;
    let (code, count) = (FSCTL_SET_COMPRESSION, Some(&raw mut count));
    unsafe { DeviceIoControl(raw(file), code, input, 2, None, 0, count, None) }?;
    Ok(())
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    let id = |path| Some(entry_of(&open(path, 0, OPEN_EXISTING).ok()?).ok()?.id);
    id(a).is_some_and(|a| Some(a) == id(b))
}

/// Deletes the files that `copy` marked, if they are still exactly the same, and the folders that
/// are empty after that. Returns how many files stayed.
pub fn delete_marked(root: &Path, is_volume: bool, marks: &mut impl Read) -> Result<u64> {
    let mut marked = HashSet::new();
    let mut line = [0u8; 32];
    while marks.read_exact(&mut line).is_ok() {
        let part = |i: usize| u64::from_le_bytes(line[i * 8..][..8].try_into().unwrap());
        marked.insert([part(0), part(1), part(2), part(3)]);
    }
    delete_in(root, is_volume, &marked, &mut HashSet::new())
}

fn delete_in(
    folder: &Path,
    is_volume: bool,
    marked: &HashSet<Mark>,
    several: &mut HashSet<u64>,
) -> Result<u64> {
    let mut stayed = 0;
    for name in list_own(folder, is_volume)?.keys() {
        let path = folder.join(name);
        let show = || format!("Could not delete {}", path.display());
        // Customers may reach these files too, so what was checked is what gets deleted.
        let file = open_to_delete(&path).with_context(show)?;
        let now = entry_of(&file)?;
        if now.is_folder() {
            stayed += delete_in(&path, false, marked, several)?;
            if list(&path)?.is_empty() {
                delete_open(file).with_context(show)?;
            }
            continue;
        }
        // Deleting one name of a file changes the times that its other names show.
        if !several.contains(&now.id) {
            if !marked.contains(&now.mark()) {
                stayed += 1;
                continue;
            }
            if now.names > 1 {
                several.insert(now.id);
            }
        }
        delete_open(file).with_context(show)?;
    }
    Ok(stayed)
}

/// Moves everything in `from` into `to`, on the same volume. A file that is in the way gets
/// another name. Can be repeated.
pub fn move_into(from: &Path, to: &Path) -> Result<()> {
    let mut there = list(to)?;
    for (name, entry) in list(from)? {
        let (source, target) = (from.join(&name), to.join(&name));
        if let Some(old) = there.remove(&name) {
            if old.is_folder() && entry.is_folder() {
                move_into(&source, &target)?;
                remove(&source)?;
                continue;
            }
            let aside = (1..)
                .map(|number| {
                    let mut aside = name.clone();
                    aside.push(format!(".before-rewind-{number}"));
                    to.join(aside)
                })
                .find(|aside| aside.symlink_metadata().is_err())
                .context("There is no free name")?;
            rename(&target, &aside)?;
        }
        rename(&source, &target)?;
    }
    Ok(())
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    let (old, new) = (HSTRING::from(from), HSTRING::from(to));
    unsafe { MoveFileExW(&old, &new, MOVEFILE_WRITE_THROUGH) }
        .with_context(|| format!("Could not move {} to {}", from.display(), to.display()))
}

/// These need NTFS and administrator rights, so they run on a real Windows only.
#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use windows::Win32::Security::{InitializeSecurityDescriptor, SECURITY_DESCRIPTOR};

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            use_backup_rights().unwrap();
            let path = std::env::temp_dir().join(format!("rewind-tree-{name}"));
            remove(&path).unwrap();
            for part in ["from", "to"] {
                fs::create_dir_all(path.join(part)).unwrap();
            }
            Folder(path)
        }
        fn from(&self, name: &str) -> PathBuf {
            self.0.join("from").join(name)
        }
        fn to(&self, name: &str) -> PathBuf {
            self.0.join("to").join(name)
        }
        fn copy(&self, thorough: bool) -> (u64, Vec<u8>) {
            let mut marks = Vec::new();
            let (from, to) = (self.from(""), self.to(""));
            let bytes = copy(&from, &to, false, thorough, Some(&mut marks)).unwrap();
            (bytes, marks)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = remove(&self.0);
        }
    }

    fn run(program: &str, args: &[&str]) {
        let out = Command::new(program).args(args).output().unwrap();
        assert!(out.status.success(), "{program} {args:?}: {out:?}");
    }

    fn entry(path: &Path) -> Entry {
        entry_of(&open(path, GENERIC_READ.0, OPEN_EXISTING).unwrap()).unwrap()
    }

    #[test]
    fn copies_everything_about_a_file() {
        let f = Folder::new("everything");
        let file = f.from(r"sub\a.txt");
        fs::create_dir_all(f.from(r"sub\empty")).unwrap();
        fs::write(&file, vec![7u8; 3_000_000]).unwrap();
        fs::write(f.from(r"sub\a.txt:note"), "in a stream").unwrap();
        fs::write(f.from("locked.txt"), "locked").unwrap();
        let locked = f.from("locked.txt").display().to_string();
        run(
            "icacls",
            &[&locked, "/inheritance:r", "/grant:r", "*S-1-5-18:R"],
        );
        run("attrib", &["+r", "+h", &file.display().to_string()]);
        let (bytes, marks) = f.copy(true);
        assert_eq!((bytes, marks.len()), (3_000_006, 64));
        assert_eq!(
            fs::read(f.to(r"sub\a.txt")).unwrap(),
            fs::read(&file).unwrap()
        );
        assert_eq!(fs::read(f.to(r"sub\a.txt:note")).unwrap(), b"in a stream");
        assert!(f.to(r"sub\empty").is_dir());
        for name in [r"sub\a.txt", "locked.txt", "sub"] {
            let (old, new) = (entry(&f.from(name)), entry(&f.to(name)));
            assert!(new.is_copy_of(&old), "{name}: {old:?} {new:?}");
            assert_eq!(new.created, old.created, "{name}");
            assert_eq!(new.attributes, old.attributes, "{name}");
        }
    }

    fn text(path: &Path) -> String {
        path.display().to_string()
    }

    fn let_users_read(path: &Path) {
        run(
            "icacls",
            &[&text(path), "/grant", "*S-1-5-32-545:(OI)(CI)RX"],
        );
    }

    /// As setup does it: to the root of the copied Windows, and to a junction that shows the games.
    #[test]
    fn rights_go_to_the_folder_or_link_itself() {
        let f = Folder::new("rights");
        let (wanted, games) = (f.0.join("wanted"), f.0.join("games"));
        let (target, link) = (f.0.join("target"), f.0.join("link"));
        for folder in [&wanted, &games, &target, &target.join("sub")] {
            fs::create_dir(folder).unwrap();
        }
        let_users_read(&wanted);
        run("cmd", &["/c", "mklink", "/j", &text(&link), &text(&games)]);
        let now = |path: &Path| rights_of(path).unwrap();
        let before = (now(&target.join("sub")), now(&games));
        for target in [&target, &link] {
            assert_ne!(now(target), now(&wanted));
            copy_rights(&wanted, target).unwrap();
            assert_eq!(now(target), now(&wanted));
        }
        assert!(now(&target).contains(";;;BU)"), "{}", now(&target));
        assert_eq!((now(&target.join("sub")), now(&games)), before);

        // The real one, which belongs to Windows and has an integrity label.
        copy_root(Path::new(r"C:\"), &target).unwrap();
        set_attributes(&target, 0).unwrap();
        assert_eq!(attributes_of(&target).unwrap(), 0);
    }

    /// For frozen drives and folders.
    #[test]
    fn a_label_is_copied_and_an_empty_list_is_none() {
        let f = Folder::new("label");
        let names = ["plain", "empty", "low", "copy"].map(|name| f.from(name));
        names.iter().for_each(|path| fs::write(path, "a").unwrap());
        let [plain, empty, low, copy] = &names;
        run("icacls", &[&text(low), "/setintegritylevel", "low"]);
        // What Windows makes of rights without a label.
        let mut nothing = SECURITY_DESCRIPTOR::default();
        let nothing = PSECURITY_DESCRIPTOR((&raw mut nothing).cast());
        let file = open(empty, (READ_CONTROL | WRITE_OWNER).0, OPEN_EXISTING).unwrap();
        unsafe {
            InitializeSecurityDescriptor(nothing, 1).unwrap();
            SetKernelObjectSecurity(raw(&file), LABEL_SECURITY_INFORMATION, nothing).unwrap();
        }
        assert_eq!(rights_of(empty).unwrap(), rights_of(plain).unwrap());
        assert_ne!(rights_of(low).unwrap(), rights_of(plain).unwrap());
        // From one kind to every other.
        for from in [plain, low, empty, low, plain] {
            copy_rights(from, copy).unwrap();
            assert_eq!(rights_of(copy).unwrap(), rights_of(from).unwrap());
        }
    }

    #[test]
    fn the_folder_itself_keeps_its_rights() {
        let f = Folder::new("top");
        let_users_read(&f.from(""));
        set_attributes(&f.from(""), FILE_ATTRIBUTE_HIDDEN.0).unwrap();
        fs::write(f.from("a"), "a").unwrap();
        f.copy(true);
        let look = |path: &Path| (rights_of(path).unwrap(), attributes_of(path).unwrap());
        assert_eq!(look(&f.to("")), look(&f.from("")));
    }

    #[test]
    fn tells_what_a_copy_lost() {
        let f = Folder::new("lost");
        for name in ["same", "rights", "hidden", "missing"] {
            fs::create_dir(f.from(name)).unwrap();
        }
        let (link, target) = (text(&f.from("link")), text(&f.from("same")));
        run("cmd", &["/c", "mklink", "/j", &link, &target]);
        f.copy(true);
        let names = ["same", "rights", "hidden", "missing", "link", "never there"];
        let find = || differences(&f.from(""), &f.to(""), &names.map(PathBuf::from));
        assert_eq!(find(), Vec::<String>::new());
        let_users_read(&f.to("rights"));
        set_attributes(&f.to("hidden"), FILE_ATTRIBUTE_HIDDEN.0).unwrap();
        remove(&f.to("missing")).unwrap();
        remove(&f.to("link")).unwrap();
        fs::create_dir(f.to("link")).unwrap();
        let found = find();
        assert_eq!(found.len(), 4, "{found:#?}");
    }

    #[test]
    fn a_second_run_copies_only_what_changed() {
        let f = Folder::new("second");
        for name in ["same", "changed", "gone", "type"] {
            fs::write(f.from(name), name).unwrap();
        }
        f.copy(true);
        let same = entry(&f.to("same"));
        fs::write(f.from("changed"), "CHANGED").unwrap();
        fs::write(f.from("new"), "new").unwrap();
        remove(&f.from("gone")).unwrap();
        remove(&f.from("type")).unwrap();
        fs::create_dir(f.from("type")).unwrap();
        f.copy(false);
        assert_eq!(entry(&f.to("same")), same, "it was copied again");
        assert_eq!(fs::read(f.to("changed")).unwrap(), b"CHANGED");
        assert_eq!(fs::read(f.to("new")).unwrap(), b"new");
        assert!(!f.to("gone").exists());
        assert!(f.to("type").is_dir());
    }

    #[test]
    fn links_stay_links() {
        let f = Folder::new("links");
        let outside = f.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("precious"), "x").unwrap();
        fs::write(f.from("one"), "twice").unwrap();
        fs::hard_link(f.from("one"), f.from("two")).unwrap();
        std::os::windows::fs::symlink_file("one", f.from("soft")).unwrap();
        let (link, target) = (f.from("junction"), outside.display().to_string());
        run(
            "cmd",
            &["/c", "mklink", "/j", &link.display().to_string(), &target],
        );
        let (bytes, marks) = f.copy(true);
        assert_eq!(bytes, 5);
        assert!(is_same_file(&f.to("one"), &f.to("two")));
        assert_eq!(fs::read_link(f.to("soft")).unwrap(), Path::new("one"));
        assert!(entry(&f.to("junction")).is_link());
        f.copy(false);
        assert_eq!(
            delete_marked(&f.from(""), false, &mut &marks[..]).unwrap(),
            0
        );
        assert_eq!(fs::read_dir(f.from("")).unwrap().count(), 0);
        assert!(outside.join("precious").exists());
    }

    #[test]
    fn a_hard_link_to_the_outside_is_refused() {
        let f = Folder::new("half-link");
        fs::write(f.from("one"), "x").unwrap();
        fs::hard_link(f.from("one"), f.0.join("outside")).unwrap();
        let error = copy(&f.from(""), &f.to(""), false, true, None).unwrap_err();
        assert!(error.to_string().contains("hard link"), "{error:#}");
    }

    #[test]
    fn deletes_only_what_was_copied() {
        let f = Folder::new("delete");
        fs::create_dir(f.from("sub")).unwrap();
        for name in ["a", "b", r"sub\c"] {
            fs::write(f.from(name), "old").unwrap();
        }
        let (_, marks) = f.copy(true);
        // The size stays the same, and the time of a file moves in steps of up to 16 ms.
        std::thread::sleep(std::time::Duration::from_millis(100));
        fs::write(f.from("b"), "NEW").unwrap();
        fs::write(f.from("later"), "later").unwrap();
        let delete = || delete_marked(&f.from(""), false, &mut &marks[..]).unwrap();
        assert_eq!(delete(), 2);
        assert_eq!(delete(), 2);
        assert!(!f.from("a").exists() && !f.from("sub").exists());
        assert_eq!(fs::read(f.from("b")).unwrap(), b"NEW");
        assert!(f.from("later").exists());
    }

    #[test]
    fn moving_back_keeps_a_file_that_is_in_the_way() {
        let f = Folder::new("back");
        for part in ["from", "to"] {
            fs::create_dir(f.0.join(part).join("sub")).unwrap();
            fs::write(f.0.join(part).join(r"sub\x"), part).unwrap();
        }
        fs::write(f.from("y"), "y").unwrap();
        move_into(&f.from(""), &f.to("")).unwrap();
        move_into(&f.from(""), &f.to("")).unwrap();
        assert_eq!(fs::read(f.to(r"sub\x")).unwrap(), b"from");
        assert_eq!(fs::read(f.to(r"sub\x.before-rewind-1")).unwrap(), b"to");
        assert!(f.to("y").exists());
        assert_eq!(fs::read_dir(f.from("")).unwrap().count(), 0);
    }
}
