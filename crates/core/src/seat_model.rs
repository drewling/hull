use crate::{ProjectId, SeatId, SourceRevision};
use serde::{Deserialize, Serialize};

/// A configured provider route selected for one seat, pinned to the host configuration that
/// resolved it. The pin is retained even when the configuration later changes or disappears.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelRoute {
    pub route_id: String,
    pub source_revision: SourceRevision,
}

impl SeatModelRoute {
    /// Creates a route reference with a bounded, non-empty route identifier.
    ///
    /// # Errors
    /// Returns [`InvalidSeatModelRoute`] when the identifier is blank, exceeds
    /// [`MAX_SEAT_MODEL_ROUTE_ID_BYTES`], or contains a control character.
    pub fn new(
        route_id: impl Into<String>,
        source_revision: SourceRevision,
    ) -> Result<Self, InvalidSeatModelRoute> {
        let route_id = route_id.into();
        if route_id.trim().is_empty()
            || route_id.len() > MAX_SEAT_MODEL_ROUTE_ID_BYTES
            || route_id.chars().any(char::is_control)
        {
            return Err(InvalidSeatModelRoute);
        }
        Ok(Self {
            route_id,
            source_revision,
        })
    }
}

/// A seat's saved route intent. `HostDefault` follows the host's default route at each fresh
/// admission; `Explicit` remains pinned to the host configuration revision that selected it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "route", rename_all = "snake_case")]
pub enum SeatModelTarget {
    HostDefault,
    Explicit(SeatModelRoute),
}

/// Maximum UTF-8 byte length of a persisted configured route identifier.
pub const MAX_SEAT_MODEL_ROUTE_ID_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InvalidSeatModelRoute;

impl std::fmt::Display for InvalidSeatModelRoute {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("seat model route identifier is invalid")
    }
}

impl std::error::Error for InvalidSeatModelRoute {}

/// Durable outcome of the most recent seat model selection transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatModelSelectionOutcome {
    Applied,
    Pending,
    Superseded,
    Cleared,
    Failed,
}

/// Persisted per-seat model selection. `current` is saved intent, not proof that the provider is
/// presently configured or reachable. `pending` becomes current only at a safe turn boundary or
/// atomically with a fresh admission. An absent legacy current value means `HostDefault`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelSelection {
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub current: SeatModelTarget,
    pub pending: Option<SeatModelTarget>,
    pub outcome: Option<SeatModelSelectionOutcome>,
}
