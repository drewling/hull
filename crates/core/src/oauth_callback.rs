//! Pure parsing shared by loopback OAuth callback listeners.

/// Bound a single connection inside the sign-in deadline so a browser's speculative
/// connection cannot hold the redirect behind it.
pub const CONNECTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);
pub const MAX_ATTEMPTS: usize = 5;

/// One bounded browser request, including the terminator but no body.
#[derive(Default)]
pub struct Header(Vec<u8>);

impl Header {
    /// Feed the next bytes. An empty chunk means EOF. Stop on completion or rejection.
    pub fn push(&mut self, chunk: &[u8]) -> std::ops::ControlFlow<Option<&str>> {
        use std::ops::ControlFlow::{Break, Continue};
        const LIMIT: usize = 8192;
        if chunk.is_empty() || chunk.len() > LIMIT - self.0.len() {
            return Break(None);
        }
        let from = self.0.len().saturating_sub(3);
        self.0.extend_from_slice(chunk);
        if self.0[from..].windows(4).any(|part| part == b"\r\n\r\n") {
            return Break(
                self.0
                    .strip_suffix(b"\r\n\r\n")
                    .and_then(|head| std::str::from_utf8(head).ok())
                    .filter(|head| !head.contains("\r\n\r\n")),
            );
        }
        if self.0.len() == LIMIT {
            Break(None)
        } else {
            Continue(())
        }
    }
}

/// Splits a strict HTTP request line into method, target, and version.
pub fn request_line(head: &str) -> Option<(&str, &str, &str)> {
    let mut parts = head.lines().next()?.split_ascii_whitespace();
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    parts.next().is_none().then_some((method, target, version))
}

#[cfg(test)]
mod tests {
    use super::request_line;

    #[test]
    fn accepts_only_a_complete_request_line() {
        assert_eq!(
            request_line("GET /callback HTTP/1.1\r\n"),
            Some(("GET", "/callback", "HTTP/1.1"))
        );
        assert_eq!(request_line("GET /callback"), None);
        assert_eq!(request_line("GET /callback HTTP/1.1 extra"), None);
    }
}
