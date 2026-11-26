use crate::{ProjectId, SeatId};
use serde::{Deserialize, Serialize};

/// A configured provider route selected for one seat.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelRoute {
    pub route_id: String,
}

impl SeatModelRoute {
    /// Creates a route reference with a bounded, non-empty route identifier.
    ///
    /// # Errors
    /// Returns [`InvalidSeatModelRoute`] when the identifier is blank, exceeds
    /// [`MAX_SEAT_MODEL_ROUTE_ID_BYTES`], or contains a control character.
    pub fn new(route_id: impl Into<String>) -> Result<Self, InvalidSeatModelRoute> {
        let route_id = route_id.into();
        if route_id.trim().is_empty()
            || route_id.len() > MAX_SEAT_MODEL_ROUTE_ID_BYTES
            || route_id.chars().any(char::is_control)
        {
            return Err(InvalidSeatModelRoute);
        }
        Ok(Self { route_id })
    }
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

/// Persisted per-seat model selection. `current` is saved intent, not proof that the provider is
/// presently configured or reachable. `pending` becomes current only at a safe turn boundary or
/// atomically with a fresh admission. An absent current value means no route is selected.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelSelection {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub revision: u64,
    pub current: Option<SeatModelRoute>,
    pub pending: Option<SeatModelRoute>,
    /// Whether the pending route was unavailable when it was last applied.
    pub pending_failed: bool,
}
