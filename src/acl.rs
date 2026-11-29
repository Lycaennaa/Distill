#![allow(unsafe_code, reason = "isolated FFI for filesystem ACL inspection")]

#[cfg(target_os = "linux")]
#[path = "acl/linux.rs"]
mod linux;
#[cfg(target_os = "macos")]
#[path = "acl/macos.rs"]
mod macos;
#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
#[path = "acl/posix.rs"]
mod posix;
#[cfg(windows)]
#[path = "acl/windows.rs"]
mod windows_acl;

#[cfg(not(windows))]
use std::fs::File;
#[cfg(not(windows))]
use std::io;

#[cfg(not(windows))]
pub fn has_disallowed_acl(file: &File) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    {
        macos::has_disallowed_acl(file)
    }
    #[cfg(target_os = "linux")]
    {
        linux::has_disallowed_acl(file)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = file;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "ACL inspection is supported only on macOS and Linux",
        ))
    }
}

#[cfg(windows)]
pub use windows_acl::{
    PrivateWindowsSecurity, validate_windows_ancestor_acl, validate_windows_parent_acl,
    validate_windows_private_acl,
};
#[cfg(all(windows, test))]
pub use windows_acl::{set_test_untrusted_subdirectory_acl, set_test_untrusted_write_acl};
