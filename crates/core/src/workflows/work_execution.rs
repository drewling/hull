use crate::{ArtifactRef, Message};
use serde::{Deserialize, Serialize};

/// Versioned, explicitly authored provider input for one persisted task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkExecutionInputV1 {
    pub version: u32,
    pub messages: Vec<Message>,
}

/// Immutable artifact reference currently selected as a task's executable input.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkExecutionInputPin {
    pub revision: u64,
    pub artifact: ArtifactRef,
}
