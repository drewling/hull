use crate::{ProjectId, SeatId};
use serde::{Deserialize, Serialize};

/// The account, model, effort and speed of one seat. Saved per seat, so changing one seat never
/// changes another. In a change request an empty model and `None` keep what the seat has.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelRoute {
    /// The saved provider connection.
    pub account: String,
    /// The provider's model ID; empty is the account's own starting model.
    pub model: String,
    /// The reasoning effort; an empty string or `None` is the model's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The faster service tier the user chose; an empty string in a change request returns to
    /// the standard speed, which is saved as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<String>,
}

impl SeatModelRoute {
    /// Creates a reference to an account, naming no model, effort or speed.
    ///
    /// # Errors
    /// Returns [`InvalidSeatModelRoute`] when the account is blank, too long or contains a
    /// control character.
    pub fn new(account: impl Into<String>) -> Result<Self, InvalidSeatModelRoute> {
        let route = Self {
            account: account.into(),
            model: String::new(),
            effort: None,
            speed: None,
        };
        route.validate()?;
        Ok(route)
    }

    /// Checks the bounds of the account and model identifiers.
    ///
    /// # Errors
    /// Returns [`InvalidSeatModelRoute`] when either is out of bounds.
    pub fn validate(&self) -> Result<(), InvalidSeatModelRoute> {
        let valid = |value: &str| {
            value.len() <= MAX_SEAT_MODEL_ROUTE_ID_BYTES && !value.chars().any(char::is_control)
        };
        if self.account.trim().is_empty() || !valid(&self.account) || !valid(&self.model) {
            return Err(InvalidSeatModelRoute);
        }
        Ok(())
    }
}

/// Maximum UTF-8 byte length of a persisted account or model identifier.
pub const MAX_SEAT_MODEL_ROUTE_ID_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InvalidSeatModelRoute;

impl std::fmt::Display for InvalidSeatModelRoute {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("seat model account or model identifier is invalid")
    }
}

impl std::error::Error for InvalidSeatModelRoute {}

/// Persisted per-seat model selection. `current` is saved intent, not proof that the provider is
/// presently configured or reachable. An absent value means the first
/// signed-in account is used, and is saved when the seat first runs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelSelection {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub current: Option<SeatModelRoute>,
}
