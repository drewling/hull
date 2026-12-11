use hull_core::ContentHash;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;

use super::{ARCHIVE_BYTE_LIMIT, UpdateError, UpdatePlatform, parse_version};

pub(super) const MANIFEST_LIMIT: usize = 4096;
pub(super) const SIGNATURE_BYTES: usize = 64;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReleaseManifest {
    schema: u32,
    product: String,
    platform: String,
    version: String,
    archive: String,
    pub(super) archive_bytes: u64,
    pub(super) sha256: ContentHash,
}

impl ReleaseManifest {
    pub(super) fn verify(
        manifest: &[u8],
        signature: &[u8],
        publisher_key: &[u8; 32],
        expected_tag: &str,
    ) -> Result<Self, UpdateError> {
        UnparsedPublicKey::new(&ED25519, publisher_key)
            .verify(manifest, signature)
            .map_err(|_| {
                UpdateError::SignatureInvalid("untrusted Windows release manifest".into())
            })?;
        let manifest: Self = serde_json::from_slice(manifest)
            .map_err(|_| UpdateError::Response("invalid Windows release manifest"))?;
        if parse_version(expected_tag).is_none()
            || manifest.schema != 1
            || manifest.product != "hull"
            || manifest.platform != "windows-x64"
            || manifest.version != expected_tag
            || manifest.archive != UpdatePlatform::WindowsX64.archive_name(expected_tag)
        {
            return Err(UpdateError::Response(
                "Windows release manifest does not match the requested update",
            ));
        }
        if manifest.archive_bytes > ARCHIVE_BYTE_LIMIT {
            return Err(UpdateError::TooLarge {
                limit: ARCHIVE_BYTE_LIMIT,
            });
        }
        Ok(manifest)
    }
}

pub(super) fn publisher_pin(hex: &str) -> Result<[u8; 32], UpdateError> {
    let invalid = || UpdateError::Response("invalid Windows update publisher pin");
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let mut pin = [0; 32];
    for (index, byte) in pin.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).map_err(|_| invalid())?;
    }
    Ok(pin)
}
