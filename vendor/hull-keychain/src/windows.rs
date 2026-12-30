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

// Legacy project data is UTF-8 JSON. A non-UTF-8 marker distinguishes a pointer from it.
// Write a fresh generation first; replacing the small root credential commits the change.
const PARTS: &[u8] = b"\xffHull1";
const MAX_BYTES: usize = 1024 * 1024;

struct Parts {
    id: uuid::Uuid,
    len: usize,
}

impl Parts {
    fn decode(blob: &[u8]) -> Result<Option<Self>, KeychainError> {
        let Some(header) = blob.strip_prefix(PARTS) else {
            return Ok(None);
        };
        let invalid = KeychainError::InvalidResponse("invalid credential manifest");
        let Some((id, len)) = header.split_at_checked(16) else {
            return Err(invalid);
        };
        let id = uuid::Uuid::from_slice(id)
            .map_err(|_| KeychainError::InvalidResponse("invalid credential generation"))?;
        let len = u32::from_le_bytes(len.try_into().map_err(|_| invalid)?) as usize;
        if !(1..=MAX_BYTES).contains(&len) {
            return Err(KeychainError::InvalidResponse("invalid credential length"));
        }
        Ok(Some(Self { id, len }))
    }

    fn names<'a>(&'a self, server: &'a str) -> impl Iterator<Item = String> + 'a {
        (0..self.len.div_ceil(MAX_BLOB_BYTES)).map(move |i| format!("{server}:{}:{i}", self.id))
    }

    // The root is the commit point. Failure to reclaim unreachable parts must not
    // make a caller roll back an edit that the next reader will already see.
    fn retire(&self, server: &str) {
        for name in self.names(server) {
            if let Err(error) = delete_blob(&name) {
                eprintln!("Hull: could not remove a retired credential part: {error}");
            }
        }
    }
}

pub fn write_credentials(
    server: &str,
    account: &str,
    password: &[u8],
) -> Result<(), KeychainError> {
    if password.is_empty() || password.len() > MAX_BYTES {
        return Err(KeychainError::InvalidResponse("invalid credential length"));
    }
    let old = read_blob(server)?
        .map(|(_, blob)| Parts::decode(&blob))
        .transpose()?
        .flatten();
    if password.len() <= MAX_BLOB_BYTES && !password.starts_with(PARTS) {
        write_blob(server, account, password)?;
    } else {
        let parts = Parts {
            id: uuid::Uuid::now_v7(),
            len: password.len(),
        };
        let header = [
            PARTS,
            parts.id.as_bytes(),
            &(parts.len as u32).to_le_bytes(),
        ]
        .concat();
        let result = parts
            .names(server)
            .zip(password.chunks(MAX_BLOB_BYTES))
            .try_for_each(|(part, data)| write_blob(&part, account, data))
            .and_then(|()| write_blob(server, account, &header));
        if let Err(error) = result {
            parts.retire(server);
            return Err(error);
        }
    }
    if let Some(old) = old {
        old.retire(server);
    }
    Ok(())
}

pub fn read_credentials(server: &str) -> Result<Option<(String, Vec<u8>)>, KeychainError> {
    let Some((account, blob)) = read_blob(server)? else {
        return Ok(None);
    };
    let Some(parts) = Parts::decode(&blob)? else {
        return Ok(Some((account, blob)));
    };
    let mut bytes = Vec::with_capacity(parts.len);
    for part in parts.names(server) {
        let Some((owner, data)) = read_blob(&part)? else {
            return Err(KeychainError::InvalidResponse("missing credential part"));
        };
        if owner != account || data.len() != MAX_BLOB_BYTES.min(parts.len - bytes.len()) {
            return Err(KeychainError::InvalidResponse("invalid credential part"));
        }
        bytes.extend(data);
    }
    Ok(Some((account, bytes)))
}

pub fn delete_credentials(server: &str) -> Result<(), KeychainError> {
    let Some((_, blob)) = read_blob(server)? else {
        return Ok(());
    };
    let parts = Parts::decode(&blob)?;
    delete_blob(server)?;
    if let Some(parts) = parts {
        parts.retire(server);
    }
    Ok(())
}

fn write_blob(server: &str, account: &str, password: &[u8]) -> Result<(), KeychainError> {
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

fn read_blob(server: &str) -> Result<Option<(String, Vec<u8>)>, KeychainError> {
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

fn delete_blob(server: &str) -> Result<(), KeychainError> {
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
    fn project_secrets_span_credentials_and_are_removed_together() {
        let server = format!("hull.project-environment.{}", uuid::Uuid::now_v7());
        let json = format!(
            r#"{{"A":"{}","B":"{}","C":"{}"}}"#,
            "a".repeat(1500),
            "b".repeat(1500),
            "c".repeat(1500)
        );
        write_credentials(&server, "environment", json.as_bytes()).unwrap();
        let (_, bytes) = read_credentials(&server).unwrap().unwrap();
        assert_eq!(bytes, json.as_bytes());
        let parts = Parts::decode(&read_blob(&server).unwrap().unwrap().1)
            .unwrap()
            .unwrap();
        delete_credentials(&server).unwrap();
        assert!(read_credentials(&server).unwrap().is_none());
        for name in parts.names(&server) {
            assert!(read_blob(&name).unwrap().is_none());
        }
    }
}
