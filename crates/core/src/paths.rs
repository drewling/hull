use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProjectRelativePath(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("path must be a non-empty project-relative path without traversal or platform roots")]
pub struct InvalidProjectRelativePath;

impl ProjectRelativePath {
    /// Creates a portable path relative to a project root.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidProjectRelativePath`] for empty, absolute, rooted, or traversing paths.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidProjectRelativePath> {
        let value = value.into();
        if value.is_empty()
            || value.starts_with('/')
            || value
                .chars()
                .any(|character| matches!(character, '\\' | ':' | '\0'))
            || value
                .split('/')
                .any(|component| component.is_empty() || component == "." || component == "..")
        {
            return Err(InvalidProjectRelativePath);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProjectRelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProjectRelativePath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ContentHash(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("content hash must be exactly 64 hexadecimal characters")]
pub struct InvalidContentHash;

impl ContentHash {
    /// Creates a normalized lowercase SHA-256 hex digest.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidContentHash`] unless the value contains exactly 64 hexadecimal digits.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidContentHash> {
        let value = value.into();
        if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(InvalidContentHash);
        }
        Ok(Self(value.to_ascii_lowercase()))
    }

    /// Computes the canonical lowercase SHA-256 digest for content bytes.
    #[must_use]
    pub fn sha256(bytes: &[u8]) -> Self {
        Self::from_sha256_digest(Sha256::digest(bytes).into())
    }

    /// Encodes an already computed SHA-256 digest.
    #[must_use]
    pub fn from_sha256_digest(digest: [u8; 32]) -> Self {
        let mut hex = String::with_capacity(64);
        for byte in digest {
            hex.push(char::from(b"0123456789abcdef"[(byte >> 4) as usize]));
            hex.push(char::from(b"0123456789abcdef"[(byte & 0x0f) as usize]));
        }
        Self(hex)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceRevision {
    pub path: ProjectRelativePath,
    pub content_hash: ContentHash,
}

impl SourceRevision {
    #[must_use]
    pub const fn new(path: ProjectRelativePath, content_hash: ContentHash) -> Self {
        Self { path, content_hash }
    }
}

/// The media type of an image models are shown, read from its first 12 bytes. `None` for any
/// other file.
#[must_use]
pub fn image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub path: ProjectRelativePath,
    pub content_hash: ContentHash,
    pub media_type: Option<String>,
}

impl ArtifactRef {
    /// Marks a durable attachment the model reads through the local file tool, never inline.
    pub const LOCAL_FILE_MEDIA_TYPE: &str = "application/x-hull-local-file";

    /// Whether the stored file is one of the images [`image_media_type`] names.
    #[must_use]
    pub fn is_image(&self) -> bool {
        matches!(
            self.media_type.as_deref(),
            Some("image/png" | "image/jpeg" | "image/webp")
        )
    }

    #[must_use]
    pub fn is_local_file(&self) -> bool {
        self.media_type.as_deref() == Some(Self::LOCAL_FILE_MEDIA_TYPE)
    }
}
