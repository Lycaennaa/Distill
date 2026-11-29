use std::fs::File;
use std::io;

#[path = "windows/sid.rs"]
mod sid;
#[cfg(test)]
#[path = "windows/test_support.rs"]
mod test_support;

use self::sid::{
    current_windows_user_sid, trusted_installer_windows_sid, well_known_windows_sid,
    windows_sid_string,
};

pub fn validate_windows_parent_acl(file: &File) -> io::Result<()> {
    validate_windows_acl(file, false, 0)
}

pub fn validate_windows_ancestor_acl(file: &File) -> io::Result<()> {
    // This right permits creating new siblings, not replacing existing path components.
    validate_windows_acl(
        file,
        false,
        windows::Win32::Storage::FileSystem::FILE_ADD_SUBDIRECTORY.0,
    )
}

pub fn validate_windows_private_acl(file: &File) -> io::Result<()> {
    validate_windows_acl(file, true, 0)
}

fn validate_windows_acl(
    file: &File,
    private: bool,
    allowed_untrusted_write_mask: u32,
) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR_CONTROL,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };

    let current_user = current_windows_user_sid()?;
    let administrators = well_known_windows_sid(WinBuiltinAdministratorsSid)?;
    let system = well_known_windows_sid(WinLocalSystemSid)?;
    let trusted_installer = trusted_installer_windows_sid()?;
    let trusted = [
        current_user.as_slice(),
        administrators.as_slice(),
        system.as_slice(),
        trusted_installer.as_slice(),
    ];
    let mut owner = PSID::default();
    let mut dacl = std::ptr::null_mut::<windows::Win32::Security::ACL>();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `file` owns a valid kernel handle; output pointers live through the call.
    let status = unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(std::ptr::addr_of_mut!(owner)),
            None,
            Some(std::ptr::addr_of_mut!(dacl)),
            None,
            Some(std::ptr::addr_of_mut!(descriptor)),
        )
    };
    if status.0 != 0 {
        return Err(windows_status_error(status.0));
    }
    let _descriptor = SecurityDescriptorGuard(descriptor);
    if owner.is_invalid() || dacl.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "log directory has a missing owner or null DACL",
        ));
    }
    // SAFETY: `owner` and the DACL are owned by the returned security descriptor.
    let owner_is_trusted = trusted.iter().any(|sid| unsafe {
        windows::Win32::Security::EqualSid(owner, PSID(sid.as_ptr().cast_mut().cast())).is_ok()
    });
    if !owner_is_trusted {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "log directory owner is not trusted",
        ));
    }
    if private {
        let mut control = SECURITY_DESCRIPTOR_CONTROL(0);
        let mut revision = 0;
        // SAFETY: `descriptor` points to a valid descriptor returned by GetSecurityInfo.
        unsafe {
            GetSecurityDescriptorControl(
                descriptor,
                std::ptr::from_mut(&mut control.0),
                std::ptr::from_mut(&mut revision),
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
        }
        if !control.contains(SE_DACL_PROTECTED) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "temporary log DACL is not protected from inheritance",
            ));
        }
    }
    validate_windows_dacl(dacl, private, allowed_untrusted_write_mask, &trusted)
}
fn windows_dword_size(size: usize) -> io::Result<u32> {
    u32::try_from(size).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows API size exceeds the DWORD limit",
        )
    })
}

fn windows_status_error(status: u32) -> io::Error {
    i32::try_from(status).map_or_else(
        |_| {
            io::Error::other(format!(
                "Windows API returned an unrepresentable error status: {status:#010x}"
            ))
        },
        io::Error::from_raw_os_error,
    )
}

fn validate_windows_dacl(
    dacl: *mut windows::Win32::Security::ACL,
    private: bool,
    allowed_untrusted_write_mask: u32,
    trusted: &[&[u8]],
) -> io::Result<()> {
    use windows::Win32::Security::{
        ACL_SIZE_INFORMATION, AclSizeInformation, GetAce, GetAclInformation, IsValidAcl,
    };

    // SAFETY: `dacl` is the valid pointer returned by GetSecurityInfo.
    if !unsafe { IsValidAcl(dacl) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "log DACL is malformed",
        ));
    }
    let mut acl_info = ACL_SIZE_INFORMATION::default();
    let acl_info_size = windows_dword_size(std::mem::size_of::<ACL_SIZE_INFORMATION>())?;
    // SAFETY: `dacl` is a valid ACL returned by GetSecurityInfo.
    unsafe {
        GetAclInformation(
            dacl,
            std::ptr::from_mut(&mut acl_info).cast(),
            acl_info_size,
            AclSizeInformation,
        )
        .map_err(|error| io::Error::other(error.to_string()))?;
    }
    for index in 0..acl_info.AceCount {
        let mut ace = std::ptr::null_mut();
        // SAFETY: `dacl` is valid and `index` is bounded by its reported ACE count.
        unsafe { GetAce(dacl, index, std::ptr::from_mut(&mut ace)) }
            .map_err(|error| io::Error::other(error.to_string()))?;
        validate_windows_ace(ace, private, allowed_untrusted_write_mask, trusted)?;
    }
    Ok(())
}

fn validate_windows_ace(
    ace: *mut std::ffi::c_void,
    private: bool,
    allowed_untrusted_write_mask: u32,
    trusted: &[&[u8]],
) -> io::Result<()> {
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, GetLengthSid, IsValidSid, PSID,
    };

    const ACCESS_ALLOWED_ACE_TYPE_VALUE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE_VALUE: u8 = 1;

    if ace.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "log DACL contains an invalid ACE",
        ));
    }
    // SAFETY: GetAce returned a pointer to an ACE in the validated DACL.
    let header = unsafe { &*ace.cast::<ACE_HEADER>() };
    if header.AceType != ACCESS_ALLOWED_ACE_TYPE_VALUE
        && header.AceType != ACCESS_DENIED_ACE_TYPE_VALUE
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "log DACL contains an unsupported ACE type",
        ));
    }
    if usize::from(header.AceSize) < 16 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "log DACL contains a truncated ACE",
        ));
    }
    let (mask, sid) = if header.AceType == ACCESS_ALLOWED_ACE_TYPE_VALUE {
        // SAFETY: the ACE type and size were checked above.
        let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        (
            allowed.Mask,
            PSID(std::ptr::addr_of!(allowed.SidStart).cast_mut().cast()),
        )
    } else {
        // SAFETY: the ACE type and size were checked above.
        let denied = unsafe { &*ace.cast::<ACCESS_DENIED_ACE>() };
        (
            denied.Mask,
            PSID(std::ptr::addr_of!(denied.SidStart).cast_mut().cast()),
        )
    };
    let inherit_only_flag =
        u8::try_from(windows::Win32::Security::INHERIT_ONLY_ACE.0).map_err(io::Error::other)?;
    if header.AceType == ACCESS_DENIED_ACE_TYPE_VALUE || header.AceFlags & inherit_only_flag != 0 {
        return Ok(());
    }
    // SAFETY: `sid` points into a validated ACE containing a minimum-size SID.
    let sid_length = usize::try_from(unsafe { GetLengthSid(sid) }).map_err(io::Error::other)?;
    if sid_length > usize::from(header.AceSize).saturating_sub(8) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "log DACL contains a malformed SID",
        ));
    }
    // SAFETY: the SID length is bounded by the validated ACE before IsValidSid reads it.
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "log DACL contains a malformed SID",
        ));
    }
    validate_windows_ace_access(mask, sid, private, allowed_untrusted_write_mask, trusted)
}

fn validate_windows_ace_access(
    mask: u32,
    sid: windows::Win32::Security::PSID,
    private: bool,
    allowed_untrusted_write_mask: u32,
    trusted: &[&[u8]],
) -> io::Result<()> {
    const MAXIMUM_ALLOWED_MASK: u32 = 0x0200_0000;
    // SAFETY: the SID is validated and points either into the ACE or a trusted SID buffer.
    let principal_is_trusted = trusted.iter().any(|known| unsafe {
        windows::Win32::Security::EqualSid(
            sid,
            windows::Win32::Security::PSID(known.as_ptr().cast_mut().cast()),
        )
        .is_ok()
    });
    if private && !principal_is_trusted {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "temporary log DACL grants access to an untrusted principal",
        ));
    }
    let untrusted_write_mask = (MAXIMUM_ALLOWED_MASK
        | windows::Win32::Foundation::GENERIC_ALL.0
        | windows::Win32::Foundation::GENERIC_WRITE.0
        | windows::Win32::Storage::FileSystem::DELETE.0
        | windows::Win32::Storage::FileSystem::FILE_ADD_FILE.0
        | windows::Win32::Storage::FileSystem::FILE_ADD_SUBDIRECTORY.0
        | windows::Win32::Storage::FileSystem::FILE_DELETE_CHILD.0
        | windows::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES.0
        | windows::Win32::Storage::FileSystem::FILE_WRITE_EA.0
        | windows::Win32::Storage::FileSystem::WRITE_DAC.0
        | windows::Win32::Storage::FileSystem::WRITE_OWNER.0)
        & !allowed_untrusted_write_mask;
    if !principal_is_trusted && mask & untrusted_write_mask != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "log directory DACL grants write access to an untrusted principal (SID {}, mask {mask:#010x})",
                windows_sid_string(sid)?,
            ),
        ));
    }
    Ok(())
}

pub struct PrivateWindowsSecurity {
    descriptor: windows::Win32::Security::SECURITY_DESCRIPTOR,
    _acl: Vec<u32>,
}

impl PrivateWindowsSecurity {
    pub fn new() -> io::Result<Self> {
        use windows::Win32::Security::{
            ACL, ACL_REVISION, AddAccessAllowedAce, InitializeAcl, InitializeSecurityDescriptor,
            SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
            SetSecurityDescriptorDacl, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        };

        let user_sid = current_windows_user_sid()?;
        let administrators = well_known_windows_sid(WinBuiltinAdministratorsSid)?;
        let system = well_known_windows_sid(WinLocalSystemSid)?;
        let mut acl = vec![0_u32; 128];
        let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
        let acl_size = windows_dword_size(std::mem::size_of_val(acl.as_slice()))?;
        // SAFETY: `acl` is suitably aligned and large enough for the bounded ACE list.
        unsafe {
            InitializeAcl(acl_ptr, acl_size, ACL_REVISION)
                .map_err(|error| io::Error::other(error.to_string()))?;
            for sid in [&user_sid, &administrators, &system] {
                AddAccessAllowedAce(
                    acl_ptr,
                    ACL_REVISION,
                    windows::Win32::Foundation::GENERIC_ALL.0,
                    windows::Win32::Security::PSID(sid.as_ptr().cast_mut().cast()),
                )
                .map_err(|error| io::Error::other(error.to_string()))?;
            }
        }

        let mut descriptor = std::mem::MaybeUninit::<SECURITY_DESCRIPTOR>::zeroed();
        // SAFETY: InitializeSecurityDescriptor initializes the official Windows descriptor.
        unsafe {
            InitializeSecurityDescriptor(
                windows::Win32::Security::PSECURITY_DESCRIPTOR(descriptor.as_mut_ptr().cast()),
                1,
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
        }
        // SAFETY: `descriptor` has been initialized and `acl_ptr` remains owned by `acl`.
        let mut descriptor = unsafe { descriptor.assume_init() };
        // SAFETY: both pointers remain valid for the lifetime of this security wrapper.
        unsafe {
            SetSecurityDescriptorDacl(
                windows::Win32::Security::PSECURITY_DESCRIPTOR(
                    std::ptr::from_mut(&mut descriptor).cast(),
                ),
                true,
                Some(acl_ptr.cast_const()),
                false,
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
            SetSecurityDescriptorControl(
                windows::Win32::Security::PSECURITY_DESCRIPTOR(
                    std::ptr::from_mut(&mut descriptor).cast(),
                ),
                SE_DACL_PROTECTED,
                SE_DACL_PROTECTED,
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
        }
        Ok(Self {
            descriptor,
            _acl: acl,
        })
    }

    pub fn security_attributes(
        &mut self,
    ) -> io::Result<windows::Win32::Security::SECURITY_ATTRIBUTES> {
        let n_length = u32::try_from(std::mem::size_of::<
            windows::Win32::Security::SECURITY_ATTRIBUTES,
        >())
        .map_err(io::Error::other)?;
        Ok(windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: n_length,
            lpSecurityDescriptor: std::ptr::from_mut(&mut self.descriptor).cast(),
            bInheritHandle: false.into(),
        })
    }
}

struct SecurityDescriptorGuard(windows::Win32::Security::PSECURITY_DESCRIPTOR);

impl Drop for SecurityDescriptorGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};

        if !self.0.is_invalid() {
            // SAFETY: GetSecurityInfo allocated this descriptor with LocalAlloc.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }
}

#[cfg(test)]
pub use test_support::{set_test_untrusted_subdirectory_acl, set_test_untrusted_write_acl};
