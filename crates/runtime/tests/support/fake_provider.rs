use std::collections::VecDeque;
use std::time::Duration;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderDelta {
    Text(String),
    ToolCallFragment(String),
    Complete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderStep {
    Stream(Vec<ProviderDelta>),
    HttpStatus {
        status: u16,
        retry_after: Option<Duration>,
    },
    Hang,
}

/// Interface-independent script consumed later by the runtime's injected provider adapter.
pub struct FakeProvider {
    steps: VecDeque<ProviderStep>,
}

impl FakeProvider {
    #[must_use]
    pub fn new(steps: impl IntoIterator<Item = ProviderStep>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
        }
    }

    pub fn next_step(&mut self) -> Option<ProviderStep> {
        self.steps.pop_front()
    }
}
