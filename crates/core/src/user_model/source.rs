use super::{
    Deserialize, ModelScope, ModelSourceId, Serialize, SourceRevision, Timestamp,
    UserModelValueError, fmt, validate_text,
};

/// Learning and model-use switches for one local source.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourcePermissions {
    learn: bool,
    use_for_model: bool,
}

impl SourcePermissions {
    /// Creates source-level learning and model-use switches.
    #[must_use]
    pub const fn new(learn: bool, use_for_model: bool) -> Self {
        Self {
            learn,
            use_for_model,
        }
    }

    /// Returns whether learning from this source is enabled.
    #[must_use]
    pub const fn learn(&self) -> bool {
        self.learn
    }

    /// Returns whether this source may be used for the model.
    #[must_use]
    pub const fn use_for_model(&self) -> bool {
        self.use_for_model
    }
}

/// Lifecycle state for a local model source.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SourceStatus {
    /// Source is available subject to its permissions.
    Active,
    /// Source was removed and must no longer contribute new evidence.
    Removed,
}

/// A pinned local source revision and its model permissions.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct ModelSource {
    id: ModelSourceId,
    scope: ModelScope,
    revision: SourceRevision,
    parser_version: String,
    permissions: SourcePermissions,
    status: SourceStatus,
    recorded_at: Timestamp,
}

impl ModelSource {
    /// Creates a source pin after validating its parser version.
    ///
    /// # Errors
    /// Returns an error when `parser_version` is empty or longer than 128 UTF-8 bytes.
    pub fn new(
        id: ModelSourceId,
        scope: ModelScope,
        revision: SourceRevision,
        parser_version: String,
        permissions: SourcePermissions,
        status: SourceStatus,
        recorded_at: Timestamp,
    ) -> Result<Self, UserModelValueError> {
        validate_text(&parser_version, 128, false)?;
        Ok(Self {
            id,
            scope,
            revision,
            parser_version,
            permissions,
            status,
            recorded_at,
        })
    }

    /// Returns the source identity.
    #[must_use]
    pub const fn id(&self) -> ModelSourceId {
        self.id
    }
    /// Returns the source scope.
    #[must_use]
    pub const fn scope(&self) -> &ModelScope {
        &self.scope
    }
    /// Returns the pinned path and content hash.
    #[must_use]
    pub const fn revision(&self) -> &SourceRevision {
        &self.revision
    }
    /// Returns the parser version pin.
    #[must_use]
    pub fn parser_version(&self) -> &str {
        &self.parser_version
    }
    /// Returns source permissions.
    #[must_use]
    pub const fn permissions(&self) -> &SourcePermissions {
        &self.permissions
    }
    /// Returns the lifecycle status.
    #[must_use]
    pub const fn status(&self) -> SourceStatus {
        self.status
    }
    /// Returns the source registration/update timestamp.
    #[must_use]
    pub const fn recorded_at(&self) -> Timestamp {
        self.recorded_at
    }
}

impl fmt::Debug for ModelSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelSource")
            .field("id", &self.id)
            .field("scope", &self.scope)
            .field("revision", &"[REDACTED]")
            .field("parser_version", &"[REDACTED]")
            .field("permissions", &self.permissions)
            .field("status", &self.status)
            .field("recorded_at", &self.recorded_at)
            .finish()
    }
}

impl<'de> Deserialize<'de> for ModelSource {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            id: ModelSourceId,
            scope: ModelScope,
            revision: SourceRevision,
            parser_version: String,
            permissions: SourcePermissions,
            status: SourceStatus,
            recorded_at: Timestamp,
        }
        let value = Repr::deserialize(deserializer)?;
        Self::new(
            value.id,
            value.scope,
            value.revision,
            value.parser_version,
            value.permissions,
            value.status,
            value.recorded_at,
        )
        .map_err(serde::de::Error::custom)
    }
}
