pub(super) const DEFAULT_UNATTENDED_TURN_LIMIT: usize = 20;
pub(super) const LANDING_OUTPUT_TOKEN_LIMIT: u32 = 1_024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CallKind {
    ToolEnabled,
    Landing,
    Stop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TurnLoop {
    limit: Option<usize>,
    completed_tool_rounds: usize,
    landing_started: bool,
}

impl TurnLoop {
    pub(super) const fn new(limit: Option<usize>) -> Self {
        Self {
            limit,
            completed_tool_rounds: 0,
            landing_started: false,
        }
    }

    pub(super) fn next_call(&mut self) -> CallKind {
        if self
            .limit
            .is_none_or(|limit| self.completed_tool_rounds < limit)
        {
            CallKind::ToolEnabled
        } else if !self.landing_started {
            self.landing_started = true;
            CallKind::Landing
        } else {
            CallKind::Stop
        }
    }

    pub(super) fn record_tool_round(&mut self) {
        self.completed_tool_rounds = self.completed_tool_rounds.saturating_add(1);
    }

    pub(super) fn can_reserve_continuation_round(&self) -> bool {
        self.limit
            .is_none_or(|limit| self.completed_tool_rounds.saturating_add(1) < limit)
    }

    pub(super) fn current_tool_round(&self) -> u64 {
        u64::try_from(self.completed_tool_rounds)
            .unwrap_or(u64::MAX)
            .saturating_add(1)
    }
}

#[cfg(test)]
mod tests {
    use super::{CallKind, DEFAULT_UNATTENDED_TURN_LIMIT, TurnLoop};

    #[test]
    fn unattended_work_gets_twenty_tool_rounds_and_one_tools_off_landing_call() {
        let mut loop_state = TurnLoop::new(Some(DEFAULT_UNATTENDED_TURN_LIMIT));
        for _ in 0..20 {
            assert_eq!(loop_state.next_call(), CallKind::ToolEnabled);
            loop_state.record_tool_round();
        }
        assert_eq!(loop_state.next_call(), CallKind::Landing);
        assert_eq!(loop_state.next_call(), CallKind::Stop);
    }

    #[test]
    fn interactive_work_is_unlimited_and_does_not_use_a_landing_call() {
        let mut loop_state = TurnLoop::new(None);
        for _ in 0..40 {
            assert_eq!(loop_state.next_call(), CallKind::ToolEnabled);
            loop_state.record_tool_round();
        }
    }

    #[test]
    fn stop_continuation_reserves_only_a_tool_enabled_round_before_landing() {
        let mut one_round = TurnLoop::new(Some(1));
        assert!(!one_round.can_reserve_continuation_round());

        let mut two_rounds = TurnLoop::new(Some(2));
        assert!(two_rounds.can_reserve_continuation_round());
        two_rounds.record_tool_round();
        assert!(!two_rounds.can_reserve_continuation_round());

        assert!(TurnLoop::new(None).can_reserve_continuation_round());
    }

    #[test]
    fn per_seat_limit_controls_rounds_without_counting_the_landing_call() {
        let limit = Some(2);
        let mut loop_state = TurnLoop::new(limit);
        assert_eq!(loop_state.current_tool_round(), 1);
        for _ in 0..2 {
            assert_eq!(loop_state.next_call(), CallKind::ToolEnabled);
            loop_state.record_tool_round();
        }
        assert_eq!(loop_state.current_tool_round(), 3);
        assert_eq!(loop_state.next_call(), CallKind::Landing);
        assert_eq!(loop_state.next_call(), CallKind::Stop);
    }
}
