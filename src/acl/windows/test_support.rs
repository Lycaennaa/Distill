use std::fs::File;
use std::io;

use super::sid::{current_windows_user_sid, well_known_windows_sid};
use super::{windows_dword_size, windows_status_error};

#[cfg(test)]
pub fn set_test_untrusted_write_acl(file: &File) -> io::Result<()> {
    set_test_untrusted_acl(file, windows::Win32::Storage::FileSystem::FILE_ADD_FILE.0)
}

#[cfg(test)]
pub fn set_test_untrusted_subdirectory_acl(file: &File) -> io::Result<()> {
    set_test_untrusted_acl(
        file,
        windows::Win32::Storage::FileSystem::FILE_ADD_SUBDIRECTORY.0,
    )
}

#[cfg(test)]
fn set_test_untrusted_acl(file: &File, access_mask: u32) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
    use windows::Win32::Security::{
        ACL, ACL_REVISION, AddAccessAllowedAce, DACL_SECURITY_INFORMATION, InitializeAcl,
        PROTECTED_DACL_SECURITY_INFORMATION, WinWorldSid,
    };

    let user = current_windows_user_sid()?;
    let world = well_known_windows_sid(WinWorldSid)?;
    let mut acl = vec![0_u32; 128];
    let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
    let acl_size = windows_dword_size(std::mem::size_of_val(acl.as_slice()))?;
    // SAFETY: the aligned ACL buffer has room for both SIDs.
    unsafe {
        InitializeAcl(acl_ptr, acl_size, ACL_REVISION)
            .map_err(|error| io::Error::other(error.to_string()))?;
        AddAccessAllowedAce(
            acl_ptr,
            ACL_REVISION,
            windows::Win32::Foundation::GENERIC_ALL.0,
            windows::Win32::Security::PSID(user.as_ptr().cast_mut().cast()),
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
        AddAccessAllowedAce(
            acl_ptr,
            ACL_REVISION,
            access_mask,
            windows::Win32::Security::PSID(world.as_ptr().cast_mut().cast()),
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
    }
    // SAFETY: `file` owns a handle with WRITE_DAC access and `acl_ptr` stays valid for the call.
    let status = unsafe {
        SetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl_ptr.cast_const()),
            None,
        )
    };
    if status.0 != 0 {
        return Err(windows_status_error(status.0));
    }
    Ok(())
}
