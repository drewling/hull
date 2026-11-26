//! Persistent Inbox failures.

#[derive(Default)]
pub(crate) struct Notices {
    pub disconnected: bool,
    pub error: Option<String>,
}

impl Notices {
    pub fn banner(&self) -> Option<&'static str> {
        self.disconnected
            .then_some("Hull is disconnected. Answers are disabled until it reconnects.")
    }
}
