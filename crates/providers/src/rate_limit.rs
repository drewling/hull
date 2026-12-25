use std::time::SystemTime;

use jiff::Timestamp;
use reqwest::header::HeaderMap;

use crate::{ProviderRateLimitWindow, RateLimitWindowKind};

#[derive(Clone, Copy)]
struct WindowHeaders {
    kind: RateLimitWindowKind,
    limit: &'static str,
    remaining: &'static str,
    reset: &'static str,
}

pub(crate) fn anthropic_windows(
    headers: &HeaderMap,
    now: SystemTime,
) -> Vec<ProviderRateLimitWindow> {
    windows(
        headers,
        now,
        &[
            WindowHeaders {
                kind: RateLimitWindowKind::Requests,
                limit: "anthropic-ratelimit-requests-limit",
                remaining: "anthropic-ratelimit-requests-remaining",
                reset: "anthropic-ratelimit-requests-reset",
            },
            WindowHeaders {
                kind: RateLimitWindowKind::Tokens,
                limit: "anthropic-ratelimit-tokens-limit",
                remaining: "anthropic-ratelimit-tokens-remaining",
                reset: "anthropic-ratelimit-tokens-reset",
            },
            WindowHeaders {
                kind: RateLimitWindowKind::InputTokens,
                limit: "anthropic-ratelimit-input-tokens-limit",
                remaining: "anthropic-ratelimit-input-tokens-remaining",
                reset: "anthropic-ratelimit-input-tokens-reset",
            },
            WindowHeaders {
                kind: RateLimitWindowKind::OutputTokens,
                limit: "anthropic-ratelimit-output-tokens-limit",
                remaining: "anthropic-ratelimit-output-tokens-remaining",
                reset: "anthropic-ratelimit-output-tokens-reset",
            },
        ],
        parse_anthropic_reset,
    )
}

fn windows(
    headers: &HeaderMap,
    now: SystemTime,
    specifications: &[WindowHeaders],
    parse_reset: fn(&str, SystemTime) -> Option<u64>,
) -> Vec<ProviderRateLimitWindow> {
    specifications
        .iter()
        .map(|specification| {
            window(
                headers,
                specification.kind,
                specification.limit,
                specification.remaining,
                specification.reset,
                now,
                parse_reset,
            )
        })
        .collect()
}

fn window(
    headers: &HeaderMap,
    kind: RateLimitWindowKind,
    limit_header: &'static str,
    remaining_header: &'static str,
    reset_header: &'static str,
    now: SystemTime,
    parse_reset: fn(&str, SystemTime) -> Option<u64>,
) -> ProviderRateLimitWindow {
    let limit = header(headers, limit_header).and_then(|value| value.parse::<u64>().ok());
    let remaining = header(headers, remaining_header).and_then(|value| value.parse::<u64>().ok());
    let used_fraction = limit
        .zip(remaining)
        .and_then(|(limit, remaining)| normalized_used_fraction(limit, remaining));
    let resets_at_unix_seconds =
        header(headers, reset_header).and_then(|value| parse_reset(value, now));
    ProviderRateLimitWindow {
        kind,
        used_fraction,
        resets_at_unix_seconds,
    }
}

fn normalized_used_fraction(limit: u64, remaining: u64) -> Option<f32> {
    if limit == 0 || remaining > limit {
        return None;
    }
    Some(((limit - remaining) as f64 / limit as f64).clamp(0.0, 1.0) as f32)
}

fn header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

fn parse_anthropic_reset(value: &str, _now: SystemTime) -> Option<u64> {
    let timestamp = value.parse::<Timestamp>().ok()?;
    (timestamp >= Timestamp::UNIX_EPOCH).then(|| u64::try_from(timestamp.as_second()).ok())?
}

#[cfg(test)]
mod tests {
    use super::anthropic_windows;
    use crate::RateLimitWindowKind;
    use reqwest::header::{HeaderMap, HeaderValue};
    use std::time::UNIX_EPOCH;

    #[test]
    fn anthropic_headers_produce_request_and_separate_token_windows() {
        let headers = headers(&[
            ("anthropic-ratelimit-requests-limit", "50"),
            ("anthropic-ratelimit-requests-remaining", "10"),
            ("anthropic-ratelimit-requests-reset", "2026-10-24T10:00:00Z"),
            ("anthropic-ratelimit-tokens-limit", "1500"),
            ("anthropic-ratelimit-tokens-remaining", "500"),
            ("anthropic-ratelimit-tokens-reset", "2026-10-24T10:01:00Z"),
            ("anthropic-ratelimit-input-tokens-limit", "1000"),
            ("anthropic-ratelimit-input-tokens-remaining", "600"),
            ("anthropic-ratelimit-output-tokens-limit", "300"),
            ("anthropic-ratelimit-output-tokens-remaining", "300"),
        ]);

        let windows = anthropic_windows(&headers, UNIX_EPOCH);

        assert_eq!(windows[0].used_fraction, Some(0.8));
        assert_eq!(
            windows[0].resets_at_unix_seconds,
            Some(
                u64::try_from(
                    "2026-10-24T10:00:00Z"
                        .parse::<jiff::Timestamp>()
                        .unwrap()
                        .as_second(),
                )
                .unwrap()
            )
        );
        assert_eq!(windows[1].kind, RateLimitWindowKind::Tokens);
        assert_eq!(windows[1].used_fraction, Some(2.0 / 3.0));
        assert_eq!(windows[2].kind, RateLimitWindowKind::InputTokens);
        assert_eq!(windows[2].used_fraction, Some(0.4));
        assert_eq!(windows[3].kind, RateLimitWindowKind::OutputTokens);
        assert_eq!(windows[3].used_fraction, Some(0.0));
    }

    #[test]
    fn absent_or_invalid_headers_remain_unknown() {
        let headers = headers(&[
            ("anthropic-ratelimit-requests-limit", "0"),
            ("anthropic-ratelimit-requests-remaining", "1"),
            ("anthropic-ratelimit-requests-reset", "later"),
        ]);

        let windows = anthropic_windows(&headers, UNIX_EPOCH);

        assert_eq!(windows[0].used_fraction, None);
        assert_eq!(windows[0].resets_at_unix_seconds, None);
        assert_eq!(windows[1].used_fraction, None);
        assert_eq!(windows[1].resets_at_unix_seconds, None);
        assert_eq!(
            super::parse_anthropic_reset("1970-01-01T01:00:01+01:00", UNIX_EPOCH),
            Some(1)
        );
        assert_eq!(
            super::parse_anthropic_reset("1969-12-31T23:59:59.5Z", UNIX_EPOCH),
            None
        );
    }

    fn headers(values: &[(&str, &str)]) -> HeaderMap {
        values
            .iter()
            .map(|(name, value)| {
                (
                    reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    HeaderValue::from_str(value).unwrap(),
                )
            })
            .collect()
    }
}
