use super::{Deserialize, Serialize};

/// Owner controls for model learning and use, disabled by default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LearningControls {
    learn_enabled: bool,
    use_enabled: bool,
}

impl LearningControls {
    /// Creates the two explicit controls. No self-answer control exists in this value.
    #[must_use]
    pub const fn new(learn_enabled: bool, use_enabled: bool) -> Self {
        Self {
            learn_enabled,
            use_enabled,
        }
    }
    /// Returns whether learning is enabled.
    #[must_use]
    pub const fn learn_enabled(self) -> bool {
        self.learn_enabled
    }
    /// Returns whether model use is enabled.
    #[must_use]
    pub const fn use_enabled(self) -> bool {
        self.use_enabled
    }
}
