//! Pure parsing shared by loopback OAuth callback listeners.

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
