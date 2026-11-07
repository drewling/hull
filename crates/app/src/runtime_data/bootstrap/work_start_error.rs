use std::{error::Error, fmt};

#[derive(Debug)]
pub(super) struct WorkStartError(String);

impl WorkStartError {
    pub(super) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for WorkStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for WorkStartError {}
