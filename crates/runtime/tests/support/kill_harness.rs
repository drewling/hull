use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Owns exactly one child process and its stdout reader for crash/restart tests.
pub struct KillHarness {
    child: Option<Child>,
    output: Receiver<String>,
    reader: Option<JoinHandle<()>>,
}

impl KillHarness {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn()?;
        let stdout = child
            .stdout
            .take()
            .expect("stdout was configured as a pipe");
        let (sender, output) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) => {
                        if sender.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            child: Some(child),
            output,
            reader: Some(reader),
        })
    }

    pub fn wait_for_output(&self, expected: &str, timeout: Duration) -> io::Result<String> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "timeout is too large"))?;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "child did not emit the expected marker",
                ));
            }
            match self.output.recv_timeout(remaining) {
                Ok(line) if line.contains(expected) => return Ok(line),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "child did not emit the expected marker",
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "child exited before emitting the expected marker",
                    ));
                }
            }
        }
    }

    /// On Unix, `Child::kill` forcefully terminates this owned child (SIGKILL).
    pub fn kill9_and_wait(&mut self) -> io::Result<ExitStatus> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| io::Error::other("child has already been waited on"))?;
        child.kill()?;
        let status = child.wait()?;
        self.child = None;
        if let Some(reader) = self.reader.take() {
            reader
                .join()
                .map_err(|_| io::Error::other("child stdout reader panicked"))?;
        }
        Ok(status)
    }
}

impl Drop for KillHarness {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
