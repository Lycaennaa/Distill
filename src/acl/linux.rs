use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

use super::posix::linux_acl_has_disallowed_access;

const LINUX_ACCESS_ACL_XATTR: &CStr = c"system.posix_acl_access";
const LINUX_DEFAULT_ACL_XATTR: &CStr = c"system.posix_acl_default";
const MAX_POSIX_ACL_BYTES: usize = 65_536;

// Linux stores extended POSIX ACLs in these xattrs. Query their size through the
// open descriptor so inspection does not allocate or copy ACL contents.
fn linux_xattr_value(fd: std::os::fd::RawFd, name: &CStr) -> io::Result<Option<Vec<u8>>> {
    // SAFETY: `name` is NUL-terminated, `fd` is borrowed, and a null buffer with
    // length zero is the documented fgetxattr size-query form.
    let size = unsafe { nix::libc::fgetxattr(fd, name.as_ptr(), std::ptr::null_mut(), 0) };
    if size < 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(nix::libc::ENODATA) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let size = usize::try_from(size)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ACL xattr size"))?;
    if size > MAX_POSIX_ACL_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ACL xattr exceeds the inspection limit",
        ));
    }
    if size == 0 {
        return Ok(Some(Vec::new()));
    }

    let mut value = vec![0_u8; size];
    // SAFETY: `value` has `size` writable bytes and the descriptor and name remain valid.
    let actual_size =
        unsafe { nix::libc::fgetxattr(fd, name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
    if actual_size < 0 {
        return Err(io::Error::last_os_error());
    }
    let actual_size = usize::try_from(actual_size)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ACL xattr size"))?;
    if actual_size != size {
        return Err(io::Error::other("ACL xattr changed during inspection"));
    }
    Ok(Some(value))
}

pub(super) fn has_disallowed_acl(file: &File) -> io::Result<bool> {
    {
        let metadata = file.metadata()?;
        let is_directory = metadata.is_dir();
        let current_uid = nix::unistd::geteuid().as_raw();
        let access_acl = linux_xattr_value(file.as_raw_fd(), LINUX_ACCESS_ACL_XATTR)?;
        let default_acl = if is_directory {
            linux_xattr_value(file.as_raw_fd(), LINUX_DEFAULT_ACL_XATTR)?
        } else {
            None
        };
        linux_acl_has_disallowed_access(
            access_acl.as_deref(),
            default_acl.as_deref(),
            current_uid,
            is_directory,
        )
    }
}

#[cfg(test)]
mod linux_tests {
    use super::{
        LINUX_ACCESS_ACL_XATTR, LINUX_DEFAULT_ACL_XATTR, has_disallowed_acl, linux_xattr_value,
    };
    use std::ffi::CStr;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> io::Result<Self> {
            let working_directory = std::env::current_dir()?;
            let directory = loop {
                let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = working_directory
                    .join(format!(".distill-acl-test-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => break Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            };
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
            let handle = File::open(directory.path())?;
            clear_acl_xattr(&handle, LINUX_ACCESS_ACL_XATTR)?;
            clear_acl_xattr(&handle, LINUX_DEFAULT_ACL_XATTR)?;
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
            Ok(directory)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn private_file(&self, name: &str) -> io::Result<File> {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.path().join(name))
        }

        fn private_subdirectory(&self, name: &str) -> io::Result<File> {
            let path = self.path().join(name);
            fs::create_dir(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            File::open(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn set_extended_acl(
        file: &File,
        name: &CStr,
        named_permissions: u16,
        mask_permissions: u16,
    ) -> io::Result<()> {
        // Linux POSIX ACL xattrs use version 2 followed by 8-byte little-endian entries.
        let current_uid = nix::unistd::geteuid().as_raw();
        let named_uid = if current_uid == 1 { 2 } else { 1 };
        let undefined_id = u32::MAX;
        let entries = [
            (0x01_u16, 0o6_u16, undefined_id),          // ACL_USER_OBJ
            (0x02_u16, named_permissions, named_uid),   // ACL_USER
            (0x04_u16, 0o0_u16, undefined_id),          // ACL_GROUP_OBJ
            (0x10_u16, mask_permissions, undefined_id), // ACL_MASK
            (0x20_u16, 0o0_u16, undefined_id),          // ACL_OTHER
        ];
        let mut acl = Vec::new();
        acl.extend_from_slice(&2_u32.to_le_bytes());
        for (tag, permissions, id) in entries {
            acl.extend_from_slice(&tag.to_le_bytes());
            acl.extend_from_slice(&permissions.to_le_bytes());
            acl.extend_from_slice(&id.to_le_bytes());
        }

        // SAFETY: the descriptor is live and the xattr name and ACL buffer remain valid
        // for the duration of fsetxattr.
        let result = unsafe {
            nix::libc::fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                acl.as_ptr().cast(),
                acl.len(),
                0,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn clear_acl_xattr(file: &File, name: &CStr) -> io::Result<()> {
        // SAFETY: `file` owns a live descriptor and `name` is a nul-terminated xattr name.
        let result = unsafe { nix::libc::fremovexattr(file.as_raw_fd(), name.as_ptr()) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(nix::libc::ENODATA) {
            Ok(())
        } else {
            Err(error)
        }
    }

    fn require(condition: bool, message: &'static str) -> io::Result<()> {
        if condition {
            Ok(())
        } else {
            Err(io::Error::other(message))
        }
    }

    #[test]
    fn private_files_and_directories_without_acls_pass() -> io::Result<()> {
        let temp = TestDirectory::new()?;
        let file = temp.private_file("private-file")?;
        let directory = temp.private_subdirectory("private-directory")?;

        require(
            !has_disallowed_acl(&file)?,
            "private file unexpectedly has an extended ACL",
        )?;
        require(
            !has_disallowed_acl(&directory)?,
            "private directory unexpectedly has an extended ACL",
        )?;
        Ok(())
    }

    #[test]
    fn access_and_default_acls_are_evaluated() -> io::Result<()> {
        let temp = TestDirectory::new()?;
        let file = temp.private_file("access-acl-file")?;
        let read_directory = temp.private_subdirectory("read-acl-directory")?;
        let write_directory = temp.private_subdirectory("write-acl-directory")?;
        let default_directory = temp.private_subdirectory("default-acl-directory")?;

        set_extended_acl(&file, LINUX_ACCESS_ACL_XATTR, 0o4, 0o4)?;
        require(
            has_disallowed_acl(&file)?,
            "untrusted file read access was not rejected",
        )?;

        set_extended_acl(&read_directory, LINUX_ACCESS_ACL_XATTR, 0o4, 0o4)?;
        require(
            !has_disallowed_acl(&read_directory)?,
            "read-only directory ACL should be permitted",
        )?;

        set_extended_acl(&write_directory, LINUX_ACCESS_ACL_XATTR, 0o2, 0o2)?;
        require(
            has_disallowed_acl(&write_directory)?,
            "untrusted directory write access was not rejected",
        )?;

        set_extended_acl(&default_directory, LINUX_DEFAULT_ACL_XATTR, 0o2, 0o2)?;
        require(
            !has_disallowed_acl(&default_directory)?,
            "valid default ACL should be constrained by child creation modes",
        )?;
        Ok(())
    }

    #[test]
    fn unexpected_xattr_inspection_errors_fail_closed() -> io::Result<()> {
        let Err(error) = linux_xattr_value(-1, LINUX_ACCESS_ACL_XATTR) else {
            return Err(io::Error::other(
                "invalid descriptors must not be treated as ACL-free",
            ));
        };
        require(
            error.raw_os_error() == Some(nix::libc::EBADF),
            "invalid descriptor did not return EBADF",
        )?;
        Ok(())
    }
}
