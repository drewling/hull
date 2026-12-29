//! One-shot startup receipt for the Windows updater handoff.

use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use hull_core::ContentHash;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

/// The update helper passes a fresh challenge only to the replacement process.
pub const NONCE_ENV: &str = "HULL_UPDATE_HEALTH_NONCE";

/// Selects the gated Store-first startup path in the replacement desktop.
pub const ACTIVATION_NONCE_ENV: &str = "HULL_UPDATE_ACTIVATION_NONCE";

/// Maximum number of bytes accepted from the subprocess for a readiness receipt.
pub const MAX_RECEIPT_BYTES: usize = 512;

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StartupPhase {
    RuntimeAttached,
    StoreReady,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StartupReceipt {
    nonce: String,
    process_id: u32,
    executable_sha256: ContentHash,
    phase: StartupPhase,
}

fn valid_nonce(nonce: &str) -> bool {
    nonce.len() == 64 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn executable_hash(path: &Path) -> io::Result<ContentHash> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(ContentHash::from_sha256_digest(digest.finalize().into()))
}

/// Writes one readiness receipt when the application has finished attaching its Runtime.
pub fn write_startup_receipt(nonce: String) -> io::Result<()> {
    // More than one window can attach to the same Runtime.
    static RUNTIME_RECEIPT_SENT: AtomicBool = AtomicBool::new(false);
    if RUNTIME_RECEIPT_SENT.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    write_receipt(&nonce, StartupPhase::RuntimeAttached)
}

fn write_receipt(nonce: &str, phase: StartupPhase) -> io::Result<()> {
    if !valid_nonce(nonce) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid startup challenge",
        ));
    }
    let receipt = StartupReceipt {
        nonce: nonce.to_owned(),
        process_id: std::process::id(),
        executable_sha256: executable_hash(&std::env::current_exe()?)?,
        phase,
    };
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, &receipt)?;
    output.write_all(b"\n")?;
    output.flush()
}

pub(super) fn activation_frame(nonce: &str) -> [u8; 65] {
    let mut frame = [b'\n'; 65];
    frame[..64].copy_from_slice(nonce.as_bytes());
    frame
}

pub(crate) fn wait_for_activation(nonce: &str) -> io::Result<()> {
    write_receipt(nonce, StartupPhase::StoreReady)?;
    let mut frame = [0; 65];
    std::io::stdin().lock().read_exact(&mut frame)?;
    if frame != activation_frame(nonce) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "update activation does not match the startup challenge",
        ));
    }
    Ok(())
}

impl super::Transaction {
    pub(super) fn verify_child_receipt(
        receipt: &[u8],
        nonce: &str,
        child: &OwnedHandle,
        process_id: u32,
        hash: &ContentHash,
        phase: StartupPhase,
    ) -> io::Result<()> {
        verify_receipt(receipt, nonce, process_id, hash, phase)?;
        // SAFETY: This is the original process handle returned by the Windows launch.
        if unsafe { WaitForSingleObject(child.as_raw_handle(), 0) } != WAIT_TIMEOUT {
            return Err(io::Error::other(
                "update candidate is no longer live after its startup receipt",
            ));
        }
        Ok(())
    }

    /// Confirms a switch only when the startup receipt matches the helper's launch expectation.
    ///
    /// The caller owns the subprocess and checks that its process handle is still live.
    pub fn confirm_started(
        &self,
        receipt: &[u8],
        nonce: &str,
        process_id: u32,
        expected_hash: &ContentHash,
    ) -> io::Result<()> {
        self.confirm_receipt(
            receipt,
            nonce,
            process_id,
            expected_hash,
            StartupPhase::RuntimeAttached,
        )
    }

    /// Authorizes a gated candidate after its Store opens. This leaves rollback pending until
    /// the caller receives a separate RuntimeAttached receipt and calls `confirm_started`.
    pub fn authorize_activation(
        &self,
        receipt: &[u8],
        nonce: &str,
        process_id: u32,
        expected_hash: &ContentHash,
    ) -> io::Result<[u8; 65]> {
        self.verify_live_receipt(
            receipt,
            nonce,
            process_id,
            expected_hash,
            StartupPhase::StoreReady,
        )?;
        Ok(activation_frame(nonce))
    }

    fn confirm_receipt(
        &self,
        receipt: &[u8],
        nonce: &str,
        process_id: u32,
        expected_hash: &ContentHash,
        phase: StartupPhase,
    ) -> io::Result<()> {
        self.verify_live_receipt(receipt, nonce, process_id, expected_hash, phase)?;
        self.confirm()
    }

    fn verify_live_receipt(
        &self,
        receipt: &[u8],
        nonce: &str,
        process_id: u32,
        expected_hash: &ContentHash,
        phase: StartupPhase,
    ) -> io::Result<()> {
        verify_receipt(receipt, nonce, process_id, expected_hash, phase)?;
        // SAFETY: Only a waitable process handle is requested for the stated PID.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process_id) };
        if handle.is_null() {
            return Err(rejected_receipt());
        }
        // SAFETY: OpenProcess returned a new owned handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: The process handle remains open and the zero timeout never blocks.
        if unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } != WAIT_TIMEOUT {
            return Err(rejected_receipt());
        }
        Ok(())
    }
}

fn rejected_receipt() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "startup receipt does not match the launched update",
    )
}

fn verify_receipt(
    receipt: &[u8],
    nonce: &str,
    process_id: u32,
    expected_hash: &ContentHash,
    phase: StartupPhase,
) -> io::Result<()> {
    if receipt.len() > MAX_RECEIPT_BYTES || !valid_nonce(nonce) || process_id == 0 {
        return Err(rejected_receipt());
    }
    let receipt: StartupReceipt =
        serde_json::from_slice(receipt).map_err(|_| rejected_receipt())?;
    if receipt.phase != phase
        || receipt.nonce != nonce
        || receipt.process_id != process_id
        || receipt.executable_sha256 != *expected_hash
    {
        return Err(rejected_receipt());
    }
    Ok(())
}
