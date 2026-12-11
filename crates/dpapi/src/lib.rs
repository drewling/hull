#![cfg(windows)]

use std::{io, ptr, slice};

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"HULLDPAP";
const VERSION: u16 = 1;
const HEADER_BYTES: usize = 14;
const MAX_PLAINTEXT_BYTES: usize = 1_048_576;
const MAX_CIPHERTEXT_BYTES: usize = MAX_PLAINTEXT_BYTES + 16_384;
pub const MAX_ENVELOPE_BYTES: usize = HEADER_BYTES + MAX_CIPHERTEXT_BYTES;

#[derive(Clone, Copy, Debug)]
pub enum Purpose {
    ProviderCredentialSnapshot,
    McpOAuthCredential,
    TaskResultCursorKey,
}

impl Purpose {
    fn entropy(self) -> &'static [u8] {
        match self {
            Self::ProviderCredentialSnapshot => b"Hull DPAPI purpose: provider credentials v1",
            Self::McpOAuthCredential => b"Hull DPAPI purpose: MCP OAuth credentials v1",
            Self::TaskResultCursorKey => b"Hull DPAPI purpose: task result cursor key v1",
        }
    }
}

/// Protects data for the current user and returns a bounded, versioned envelope.
///
/// # Errors
/// Returns an error for empty or oversized input, allocation failure, or DPAPI failure.
pub fn protect_current_user(purpose: Purpose, plaintext: &[u8]) -> io::Result<Vec<u8>> {
    if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_BYTES {
        return Err(invalid_data(
            "plaintext size is outside the supported bound",
        ));
    }
    let mut input = blob_from(plaintext)?;
    let mut entropy = blob_from(purpose.entropy())?;
    let mut protected = LocalBlob::new(false);
    // SAFETY: all input blobs live across the call, reserved and prompt are null, and the
    // output blob is released with LocalFree below. No machine-scope flag is supplied.
    let ok = unsafe {
        CryptProtectData(
            &mut input,
            ptr::null(),
            &mut entropy,
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut protected.data,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let cipher_len = protected.data.cbData as usize;
    if cipher_len == 0 || cipher_len > MAX_CIPHERTEXT_BYTES {
        return Err(invalid_data(
            "DPAPI ciphertext size is outside the supported bound",
        ));
    }
    let mut envelope = Vec::with_capacity(HEADER_BYTES + cipher_len);
    envelope.extend_from_slice(MAGIC);
    envelope.extend_from_slice(&VERSION.to_le_bytes());
    envelope.extend_from_slice(&(cipher_len as u32).to_le_bytes());
    // SAFETY: successful CryptProtectData returned cbData readable bytes at pbData.
    let ciphertext = unsafe { slice::from_raw_parts(protected.data.pbData, cipher_len) };
    envelope.extend_from_slice(ciphertext);
    Ok(envelope)
}

/// Opens a versioned envelope for the current user and bounds the returned plaintext.
///
/// # Errors
/// Returns an error for malformed envelopes, purpose mismatch, oversize payloads, or DPAPI
/// integrity/decryption failure.
pub fn unprotect_current_user(
    purpose: Purpose,
    envelope: &[u8],
    max_plaintext_bytes: usize,
) -> io::Result<Zeroizing<Vec<u8>>> {
    if max_plaintext_bytes == 0 || max_plaintext_bytes > MAX_PLAINTEXT_BYTES {
        return Err(invalid_data(
            "plaintext limit is outside the supported bound",
        ));
    }
    if envelope.len() < HEADER_BYTES || &envelope[..8] != MAGIC {
        return Err(invalid_data("DPAPI envelope header is invalid"));
    }
    let version = u16::from_le_bytes([envelope[8], envelope[9]]);
    if version != VERSION {
        return Err(invalid_data("DPAPI envelope version is unsupported"));
    }
    let cipher_len =
        u32::from_le_bytes([envelope[10], envelope[11], envelope[12], envelope[13]]) as usize;
    if cipher_len == 0
        || cipher_len > MAX_CIPHERTEXT_BYTES
        || envelope.len() != HEADER_BYTES + cipher_len
    {
        return Err(invalid_data("DPAPI envelope length is invalid"));
    }
    let mut ciphertext = blob_from(&envelope[HEADER_BYTES..])?;
    let mut entropy = blob_from(purpose.entropy())?;
    let mut plaintext = LocalBlob::new(true);
    // SAFETY: input and entropy blobs remain valid across the call. Output is released below.
    let ok = unsafe {
        CryptUnprotectData(
            &mut ciphertext,
            ptr::null_mut(),
            &mut entropy,
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut plaintext.data,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let plain_len = plaintext.data.cbData as usize;
    if plain_len == 0 || plain_len > max_plaintext_bytes {
        return Err(invalid_data(
            "DPAPI plaintext size is outside the requested bound",
        ));
    }
    // SAFETY: successful CryptUnprotectData returned cbData readable bytes at pbData.
    let recovered = unsafe { slice::from_raw_parts(plaintext.data.pbData, plain_len) };
    let result = Zeroizing::new(recovered.to_vec());
    Ok(result)
}

struct LocalBlob {
    data: CRYPT_INTEGER_BLOB,
    zeroize_on_drop: bool,
}

impl LocalBlob {
    fn new(zeroize_on_drop: bool) -> Self {
        Self {
            data: CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: ptr::null_mut(),
            },
            zeroize_on_drop,
        }
    }
}

impl Drop for LocalBlob {
    fn drop(&mut self) {
        if self.data.pbData.is_null() {
            return;
        }
        // SAFETY: DPAPI allocated output blobs with the local allocator and cbData describes
        // the readable allocation. Plaintext output is cleared before releasing that allocation.
        unsafe {
            if self.zeroize_on_drop {
                slice::from_raw_parts_mut(self.data.pbData, self.data.cbData as usize).zeroize();
            }
            LocalFree(self.data.pbData.cast());
        }
    }
}

fn blob_from(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let length =
        u32::try_from(bytes.len()).map_err(|_| invalid_data("DPAPI input is too large"))?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> [u8; 32] {
        std::array::from_fn(|index| index as u8)
    }

    #[test]
    fn current_user_roundtrip_and_tamper_rejection() {
        let plaintext = fixture();
        let envelope = protect_current_user(Purpose::TaskResultCursorKey, &plaintext).unwrap();
        let recovered =
            unprotect_current_user(Purpose::TaskResultCursorKey, &envelope, plaintext.len())
                .unwrap();
        assert_eq!(&*recovered, &plaintext);

        let mut tampered = envelope;
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(unprotect_current_user(Purpose::TaskResultCursorKey, &tampered, 32).is_err());
    }

    #[test]
    fn purpose_mismatch_is_rejected() {
        let envelope = protect_current_user(Purpose::TaskResultCursorKey, &fixture()).unwrap();
        assert!(
            unprotect_current_user(Purpose::ProviderCredentialSnapshot, &envelope, 32).is_err()
        );
    }

    #[test]
    fn malformed_and_oversized_lengths_are_rejected_before_dpapi() {
        let envelope = protect_current_user(Purpose::TaskResultCursorKey, &fixture()).unwrap();
        assert!(unprotect_current_user(Purpose::TaskResultCursorKey, &[], 32).is_err());
        assert!(unprotect_current_user(Purpose::TaskResultCursorKey, &envelope[..13], 32).is_err());
        let mut wrong_length = envelope.clone();
        wrong_length[10..14].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(unprotect_current_user(Purpose::TaskResultCursorKey, &wrong_length, 32).is_err());
        assert!(unprotect_current_user(Purpose::TaskResultCursorKey, &envelope, 31).is_err());
    }
}
