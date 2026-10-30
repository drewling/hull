use hull_core::CommandId;
use hull_store::HostConversationTurn;
use tokio::sync::broadcast;

use super::Runtime;

/// A non-durable host-conversation update. `command_id` scopes updates to one admitted turn and
/// `sequence` orders deltas before the terminal reconciliation event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostConversationStreamEvent {
    pub command_id: CommandId,
    pub sequence: u64,
    pub update: HostConversationStreamUpdate,
}

/// Provisional text is replaceable; a persisted turn or an explicit reconciliation request ends
/// the live stream without claiming more than Runtime knows. A settled turn replaces provisional
/// text rather than appending to it, because the persisted answer is trimmed and authoritative.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostConversationStreamUpdate {
    TextDelta(String),
    TurnSettled(HostConversationTurn),
    ReconcileRequired,
}

impl Runtime {
    /// Receives bounded provisional host-conversation updates. Subscribe before admission and
    /// filter by `command_id`. Updates are not persisted or replayed. A replay or a second caller
    /// observing an in-flight `Pending` turn receives no events, so read history and poll while it
    /// remains pending. On `RecvError::Lagged`, reconcile from
    /// [`Self::host_conversation_history`] because the terminal event may have been lost. Replace
    /// provisional text with a `TurnSettled` answer rather than appending it. `Uncertain` does not
    /// prove that the provider received the message, including when cancellation wins before
    /// dispatch. The persisted turn is authoritative.
    #[must_use]
    pub fn subscribe_host_conversation(&self) -> broadcast::Receiver<HostConversationStreamEvent> {
        self.inner.host_conversation_provisional.subscribe()
    }

    pub(super) fn publish_host_conversation_update(
        &self,
        command_id: CommandId,
        sequence: &mut u64,
        update: HostConversationStreamUpdate,
    ) {
        *sequence = sequence.saturating_add(1);
        // No receiver is normal before a caller subscribes or after it disconnects.
        let _ = self
            .inner
            .host_conversation_provisional
            .send(HostConversationStreamEvent {
                command_id,
                sequence: *sequence,
                update,
            });
    }
}
