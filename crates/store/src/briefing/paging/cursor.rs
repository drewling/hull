use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hull_core::{AwayBriefingInput, AwayIntervalId, ProjectId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{StoreError, cursor_signing::CursorKeyFile};

const CURSOR_VERSION: u8 = 1;
pub(super) const MAX_CURSOR_BYTES: usize = 4_096;

#[derive(Serialize)]
struct ScopePayload<'a> {
    interval: AwayIntervalId,
    projects: &'a [ProjectId],
    include_host: bool,
}

pub(super) struct CursorPagePosition {
    pub(super) start_activity_id: i64,
    pub(super) high_water_activity_id: i64,
    pub(super) last_occurred_at: String,
    pub(super) last_item_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AwayBriefingCursor {
    version: u8,
    pub(super) interval: AwayIntervalId,
    scope_fingerprint: String,
    pub(super) start_activity_id: i64,
    pub(super) high_water_activity_id: i64,
    pub(super) last_occurred_at: String,
    pub(super) last_item_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    mac: String,
}

impl AwayBriefingCursor {
    pub(super) fn new(
        input: &AwayBriefingInput,
        position: CursorPagePosition,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            version: CURSOR_VERSION,
            interval: input.interval,
            scope_fingerprint: scope_fingerprint(
                input.interval,
                &input.authorized_projects,
                input.include_host,
            )?,
            start_activity_id: position.start_activity_id,
            high_water_activity_id: position.high_water_activity_id,
            last_occurred_at: position.last_occurred_at,
            last_item_id: position.last_item_id,
            mac: String::new(),
        })
    }

    pub(super) fn verify_scope(&self, input: &AwayBriefingInput) -> Result<(), StoreError> {
        if self.version != CURSOR_VERSION
            || self.interval != input.interval
            || self.start_activity_id < 0
            || self.high_water_activity_id < self.start_activity_id
            || self.last_occurred_at.is_empty()
            || self.last_item_id.is_empty()
        {
            return Err(StoreError::InvalidCursor);
        }
        if self.scope_fingerprint
            != scope_fingerprint(
                input.interval,
                &input.authorized_projects,
                input.include_host,
            )?
        {
            return Err(StoreError::AwayBriefingScopeChanged);
        }
        Ok(())
    }

    pub(super) fn encode(mut self, key_file: &CursorKeyFile) -> Result<String, StoreError> {
        self.mac.clear();
        let payload = serde_json::to_vec(&self)?;
        self.mac = key_file.sign_away_briefing(&payload)?;
        let encoded = serde_json::to_string(&self)?;
        if encoded.len() > MAX_CURSOR_BYTES {
            return Err(StoreError::LimitExceeded);
        }
        Ok(encoded)
    }

    pub(super) fn decode(encoded: &str, key_file: &CursorKeyFile) -> Result<Self, StoreError> {
        if encoded.len() > MAX_CURSOR_BYTES {
            return Err(StoreError::InvalidCursor);
        }
        let mut cursor: Self =
            serde_json::from_str(encoded).map_err(|_| StoreError::InvalidCursor)?;
        let supplied_mac = std::mem::take(&mut cursor.mac);
        let payload = serde_json::to_vec(&cursor).map_err(|_| StoreError::InvalidCursor)?;
        key_file.verify_away_briefing(&payload, &supplied_mac)?;
        cursor.mac = supplied_mac;
        if cursor.version != CURSOR_VERSION {
            return Err(StoreError::InvalidCursor);
        }
        Ok(cursor)
    }
}

fn scope_fingerprint(
    interval: AwayIntervalId,
    projects: &[ProjectId],
    include_host: bool,
) -> Result<String, StoreError> {
    let payload = serde_json::to_vec(&ScopePayload {
        interval,
        projects,
        include_host,
    })?;
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(payload)))
}
