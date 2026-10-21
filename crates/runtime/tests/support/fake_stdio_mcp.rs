use std::collections::VecDeque;
use std::io::{self, BufRead, Write};

/// A line-oriented stdio fixture that returns scripted JSON-RPC responses.
/// The transport adapter and protocol assertions are added after F1/F4 contracts are stable.
pub struct FakeStdioMcpServer {
    responses: VecDeque<String>,
}

impl FakeStdioMcpServer {
    #[must_use]
    pub fn new(responses: impl IntoIterator<Item = String>) -> Self {
        Self {
            responses: responses.into_iter().collect(),
        }
    }

    pub fn serve<R, W>(&mut self, mut input: R, mut output: W) -> io::Result<usize>
    where
        R: BufRead,
        W: Write,
    {
        let mut served = 0;
        while let Some(response) = self.responses.pop_front() {
            let mut request = String::new();
            if input.read_line(&mut request)? == 0 {
                break;
            }
            output.write_all(response.as_bytes())?;
            output.write_all(b"\n")?;
            output.flush()?;
            served += 1;
        }
        Ok(served)
    }
}
