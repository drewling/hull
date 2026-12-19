#[derive(Default)]
pub(super) struct TurnLoop {
    completed_tool_rounds: usize,
}

impl TurnLoop {
    pub(super) fn record_tool_round(&mut self) {
        self.completed_tool_rounds = self.completed_tool_rounds.saturating_add(1);
    }

    pub(super) fn current_tool_round(&self) -> u64 {
        u64::try_from(self.completed_tool_rounds)
            .unwrap_or(u64::MAX)
            .saturating_add(1)
    }
}
