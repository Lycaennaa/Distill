use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

const ACL_TYPE_EXTENDED: i32 = 0x0000_0100;
const ACL_FIRST_ENTRY: c_int = 0;
const ACL_NEXT_ENTRY: c_int = -1;
const ACL_EXTENDED_DENY: c_int = 2;

unsafe extern "C" {
    fn acl_get_fd_np(fd: i32, acl_type: i32) -> *mut c_void;
    fn acl_get_entry(acl: *mut c_void, entry_id: c_int, entry_p: *mut *mut c_void) -> c_int;
    fn acl_get_tag_type(entry_d: *mut c_void, tag_type_p: *mut c_int) -> c_int;
    fn acl_free(object: *mut c_void) -> i32;
}

fn macos_acl_has_allow_entry(acl: *mut c_void) -> io::Result<bool> {
    let mut entry_id = ACL_FIRST_ENTRY;
    let mut found_entry = false;
    loop {
        let mut entry = std::ptr::null_mut();
        // SAFETY: `acl` is a live ACL returned by acl_get_fd_np, and `entry` is
        // a writable output slot for the opaque entry pointer.
        if unsafe { acl_get_entry(acl, entry_id, std::ptr::addr_of_mut!(entry)) } != 0 {
            let error = io::Error::last_os_error();
            // Darwin reports EINVAL after ACL_NEXT_ENTRY has returned the last entry.
            if found_entry
                && entry_id == ACL_NEXT_ENTRY
                && error.raw_os_error() == Some(nix::libc::EINVAL)
            {
                return Ok(false);
            }
            return Err(error);
        }
        found_entry = true;

        let mut tag_type = 0;
        // SAFETY: `entry` is returned by acl_get_entry and remains valid while
        // `acl` remains allocated.
        if unsafe { acl_get_tag_type(entry, std::ptr::addr_of_mut!(tag_type)) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if tag_type != ACL_EXTENDED_DENY {
            return Ok(true);
        }
        entry_id = ACL_NEXT_ENTRY;
    }
}

pub(super) fn has_disallowed_acl(file: &File) -> io::Result<bool> {
    {
        // SAFETY: `file` owns a live descriptor and ACL_TYPE_EXTENDED is a valid macOS ACL type.
        let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
        if acl.is_null() {
            let error = io::Error::last_os_error();
            return if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::Unsupported
            ) {
                Ok(false)
            } else {
                Err(error)
            };
        }

        let inspection = macos_acl_has_allow_entry(acl);
        // SAFETY: `acl` is the owned non-null value returned by acl_get_fd_np above.
        let free_status = unsafe { acl_free(acl) };
        let disallowed = inspection?;
        if free_status != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(disallowed)
    }
}
