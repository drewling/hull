//! Project secrets in the current user's Windows Credential Manager.

use crate::{KeychainError, KeychainOperation};
use std::{ffi::c_void, io, ptr, slice};
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    },
};

// Windows limits generic credential blobs to 2,560 bytes.
const MAX_BLOB_BYTES: usize = 2_560;

fn target(server: &str) -> Vec<u16> {
    format!("Hull:{server}").encode_utf16().chain([0]).collect()
}

fn error(operation: KeychainOperation) -> KeychainError {
    KeychainError::Security {
        operation,
        status: io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default(),
    }
}

pub fn write_credentials(
    server: &str,
    account: &str,
    password: &[u8],
) -> Result<(), KeychainError> {
    if password.is_empty() || password.len() > MAX_BLOB_BYTES {
        return Err(KeychainError::InvalidResponse(
            "credential size exceeds Windows limit",
        ));
    }
    let mut target = target(server);
    let mut username: Vec<u16> = account.encode_utf16().chain([0]).collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        CredentialBlobSize: password.len() as u32,
        CredentialBlob: password.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: username.as_mut_ptr(),
        ..CREDENTIALW::default()
    };
    // SAFETY: The UTF-16 strings and blob remain alive for the call. No UI is requested.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(error(KeychainOperation::Update));
    }
    Ok(())
}

pub fn read_credentials(server: &str) -> Result<Option<(String, Vec<u8>)>, KeychainError> {
    let target = target(server);
    let mut raw: *mut CREDENTIALW = ptr::null_mut();
    // SAFETY: The target is NUL terminated and raw is an output pointer released with CredFree.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        if io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(error(KeychainOperation::Read));
    }
    struct Credential(*mut CREDENTIALW);
    impl Drop for Credential {
        fn drop(&mut self) {
            // SAFETY: CredReadW allocated this pointer, which is freed exactly once.
            unsafe { CredFree(self.0.cast::<c_void>()) };
        }
    }
    let credential = Credential(raw);
    // SAFETY: A successful CredReadW returns a valid CREDENTIALW until CredFree.
    let value = unsafe { &*credential.0 };
    if value.CredentialBlobSize as usize > MAX_BLOB_BYTES
        || (value.CredentialBlobSize > 0 && value.CredentialBlob.is_null())
        || value.UserName.is_null()
    {
        return Err(KeychainError::InvalidResponse("invalid Windows credential"));
    }
    let account_len = unsafe { (0..256).find(|&i| *value.UserName.add(i) == 0) }.ok_or(
        KeychainError::InvalidResponse("invalid Windows credential account"),
    )?;
    // SAFETY: The account was bounded by a NUL above and the blob was validated.
    let account = String::from_utf16(unsafe { slice::from_raw_parts(value.UserName, account_len) })
        .map_err(|_| KeychainError::InvalidResponse("invalid Windows credential account"))?;
    let bytes = if value.CredentialBlobSize == 0 {
        Vec::new()
    } else {
        // SAFETY: CredReadW owns this blob and its reported length was checked above.
        unsafe { slice::from_raw_parts(value.CredentialBlob, value.CredentialBlobSize as usize) }
            .to_vec()
    };
    Ok(Some((account, bytes)))
}

pub fn delete_credentials(server: &str) -> Result<(), KeychainError> {
    let target = target(server);
    // SAFETY: The target is NUL terminated and no UI is requested.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        if io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(());
        }
        return Err(error(KeychainOperation::Delete));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_credential_roundtrip_update_and_delete() {
        let server = format!(
            "hull.keychain.test.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        assert_eq!(read_credentials(&server).unwrap(), None);
        write_credentials(&server, "environment", b"first").unwrap();
        assert_eq!(
            read_credentials(&server).unwrap(),
            Some(("environment".into(), b"first".to_vec()))
        );
        write_credentials(&server, "environment", b"second").unwrap();
        assert_eq!(
            read_credentials(&server).unwrap(),
            Some(("environment".into(), b"second".to_vec()))
        );
        delete_credentials(&server).unwrap();
        delete_credentials(&server).unwrap();
        assert_eq!(read_credentials(&server).unwrap(), None);
    }

    #[test]
    fn oversize_blob_is_rejected_without_writing() {
        let server = format!("hull.keychain.oversize.{}", std::process::id());
        assert!(write_credentials(&server, "environment", &[0; MAX_BLOB_BYTES + 1]).is_err());
        assert_eq!(read_credentials(&server).unwrap(), None);
    }
}
