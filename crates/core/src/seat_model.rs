use crate::{ProjectId, SeatId};
use serde::{Deserialize, Serialize};

/// The model, effort and speed of one seat. Saved per seat, so changing one seat never changes
/// another. In a change request `None` keeps what the seat has.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelRoute {
    pub route_id: String,
    /// The reasoning effort; an empty string is the model's own default. `None` in a saved
    /// selection runs at the level its route is configured with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The faster service tier the user chose; an empty string in a change request returns to
    /// the standard speed, which is saved as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<String>,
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
        Ok(Self {
            route_id,
            effort: None,
            speed: None,
        })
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
/// presently configured or reachable. An absent value means the first
/// signed-in route is used, and is saved when the seat first runs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelSelection {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub current: Option<SeatModelRoute>,
}
