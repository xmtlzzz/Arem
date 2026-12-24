//! Read-only detection of the current process's Windows integrity level.

#[cfg(windows)]
mod windows {
    use std::mem::size_of;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    };
    use windows::Win32::System::SystemServices::SECURITY_MANDATORY_MEDIUM_RID;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use crate::{raw_handle, take_handle};

    pub(super) fn is_low_integrity_process() -> bool {
        matches!(
            current_integrity_rid(),
            Some(rid) if rid < SECURITY_MANDATORY_MEDIUM_RID as u32
        )
    }

    fn current_integrity_rid() -> Option<u32> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
        let token = unsafe { take_handle(token) };

        let mut needed = 0u32;
        let _ = unsafe {
            GetTokenInformation(
                raw_handle(&token),
                TokenIntegrityLevel,
                None,
                0,
                &mut needed,
            )
        };
        if needed < size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
            return None;
        }
        // usize words keep the buffer suitably aligned for TOKEN_MANDATORY_LABEL and its SID.
        let mut buffer = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        let mut returned = 0u32;
        unsafe {
            GetTokenInformation(
                raw_handle(&token),
                TokenIntegrityLevel,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &mut returned,
            )
        }
        .ok()?;
        if (returned as usize) < size_of::<TOKEN_MANDATORY_LABEL>() {
            return None;
        }
        // SAFETY: the aligned buffer was filled with TOKEN_MANDATORY_LABEL by GetTokenInformation.
        let label = unsafe { &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>() };
        let sid = label.Label.Sid;
        if sid.is_invalid() {
            return None;
        }
        // SAFETY: the SID lives inside the buffer returned by GetTokenInformation.
        let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
        if count_ptr.is_null() {
            return None;
        }
        let count = unsafe { *count_ptr };
        if count == 0 {
            return None;
        }
        // SAFETY: the integrity RID is the last sub-authority of the SID.
        let rid_ptr = unsafe { GetSidSubAuthority(sid, u32::from(count - 1)) };
        if rid_ptr.is_null() {
            return None;
        }
        Some(unsafe { *rid_ptr })
    }
}

/// Returns `true` when the current process runs below Windows Medium Integrity
/// Level (for example, Low or Untrusted), and `false` otherwise.
pub fn is_low_integrity_process() -> bool {
    #[cfg(windows)]
    {
        windows::is_low_integrity_process()
    }
    #[cfg(not(windows))]
    {
        false
    }
}
