use std::io;

use super::windows_dword_size;

pub(super) fn current_windows_user_sid() -> io::Result<Vec<u8>> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    struct TokenHandle(HANDLE);
    impl Drop for TokenHandle {
        fn drop(&mut self) {
            // SAFETY: this handle was returned by OpenProcessToken and is owned here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    let mut token = HANDLE::default();
    // SAFETY: OpenProcessToken writes one owned token handle to `token`.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            std::ptr::from_mut(&mut token),
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    let _token = TokenHandle(token);
    let mut required = 0_u32;
    // SAFETY: this size query intentionally supplies no buffer.
    let _ = unsafe {
        GetTokenInformation(token, TokenUser, None, 0, std::ptr::from_mut(&mut required))
    };
    if required == 0 {
        return Err(io::Error::other(
            "cannot determine current Windows user SID size",
        ));
    }
    let buffer_size = usize::try_from(required).map_err(io::Error::other)?;
    let mut buffer = vec![0_u64; buffer_size.div_ceil(std::mem::size_of::<u64>())];
    // SAFETY: the aligned buffer has the size reported by GetTokenInformation.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            required,
            std::ptr::from_mut(&mut required),
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    // SAFETY: TokenUser filled the buffer with a TOKEN_USER structure.
    let token_user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_bytes(token_user.User.Sid)
}

pub(super) fn well_known_windows_sid(
    sid_type: windows::Win32::Security::WELL_KNOWN_SID_TYPE,
) -> io::Result<Vec<u8>> {
    use windows::Win32::Security::{CreateWellKnownSid, PSID};

    let mut storage = [0_u32; 17];
    let mut size = windows_dword_size(std::mem::size_of_val(&storage))?;
    // SAFETY: the aligned output buffer is large enough for any well-known SID.
    unsafe {
        CreateWellKnownSid(
            sid_type,
            None,
            Some(PSID(storage.as_mut_ptr().cast())),
            std::ptr::from_mut(&mut size),
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    sid_bytes(PSID(storage.as_mut_ptr().cast()))
}
pub(super) fn trusted_installer_windows_sid() -> io::Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows::Win32::Security::PSID;

    let mut sid = PSID::default();
    // SAFETY: the generated API writes one locally allocated SID to `sid`.
    unsafe {
        ConvertStringSidToSidW(
            windows::core::w!("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"),
            std::ptr::addr_of_mut!(sid),
        )
    }
    .map_err(|error| io::Error::other(error.to_string()))?;
    // SAFETY: the SID returned by ConvertStringSidToSidW is valid until LocalFree.
    let result = sid_bytes(sid);
    // SAFETY: ConvertStringSidToSidW allocates its output with LocalAlloc.
    let _ = unsafe { LocalFree(Some(HLOCAL(sid.0))) };
    result
}

fn sid_bytes(sid: windows::Win32::Security::PSID) -> io::Result<Vec<u8>> {
    use windows::Win32::Security::{GetLengthSid, IsValidSid};

    if sid.is_invalid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows returned a null SID",
        ));
    }
    // SAFETY: `sid` is returned by the current process token or CreateWellKnownSid.
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows returned an invalid SID",
        ));
    }
    // SAFETY: the SID has just been validated.
    let length = usize::try_from(unsafe { GetLengthSid(sid) }).map_err(io::Error::other)?;
    // SAFETY: a valid SID has `length` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), length) };
    Ok(bytes.to_vec())
}
pub(super) fn windows_sid_string(sid: windows::Win32::Security::PSID) -> io::Result<String> {
    let bytes = sid_bytes(sid)?;
    let invalid_length = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows returned an invalid SID length",
        )
    };
    let header = bytes.get(..8).ok_or_else(invalid_length)?;
    let mut header_bytes = header.iter().copied();
    let revision = header_bytes.next().ok_or_else(invalid_length)?;
    let sub_authority_count = usize::from(header_bytes.next().ok_or_else(invalid_length)?);
    let expected_length = sub_authority_count
        .checked_mul(4)
        .and_then(|length| length.checked_add(8))
        .ok_or_else(invalid_length)?;
    if bytes.len() != expected_length {
        return Err(invalid_length());
    }
    let identifier_authority = bytes
        .get(2..8)
        .ok_or_else(invalid_length)?
        .iter()
        .fold(0_u64, |authority, byte| (authority << 8) | u64::from(*byte));
    let mut display = format!("S-{revision}-{identifier_authority}");
    let sub_authority_bytes = bytes.get(8..).ok_or_else(invalid_length)?;
    let (sub_authorities, remainder) = sub_authority_bytes.as_chunks::<4>();
    if !remainder.is_empty() {
        return Err(invalid_length());
    }
    for sub_authority in sub_authorities {
        let sub_authority = u32::from_le_bytes(*sub_authority);
        display.push('-');
        display.push_str(&sub_authority.to_string());
    }
    Ok(display)
}
