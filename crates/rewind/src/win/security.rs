//! Rights for new objects, as text in the language of Windows for it (SDDL).

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::core::PCWSTR;

/// Gives `create` what Windows needs to create something with these rights.
pub fn with_rights<T>(
    rights: PCWSTR,
    create: impl FnOnce(&SECURITY_ATTRIBUTES) -> windows::core::Result<T>,
) -> Result<windows::core::Result<T>> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rights,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .context("Windows did not understand the rights")?;
    let created = create(&SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    });
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    Ok(created)
}
