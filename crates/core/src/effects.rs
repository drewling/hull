use serde::{Deserialize, Serialize};

/// Immutable effect classification supplied by the Runtime tool registration.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolEffectClass {
    ConstrainedOrdinary,
    Spending,
    ClientFacingSend,
    Irreversible,
    CredentialOrAccessChange,
    #[default]
    Unclassified,
}
