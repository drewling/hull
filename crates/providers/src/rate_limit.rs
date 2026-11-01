use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::DateTime;
use reqwest::header::HeaderMap;

use crate::{ProviderRateLimitWindow, RateLimitWindowKind};

#[derive(Clone, Copy)]
struct WindowHeaders {
    kind: RateLimitWindowKind,
    limit: &'static str,
    remaining: &'static str,
    reset: &'static str,
}

pub(crate) fn openai_windows(headers: &HeaderMap, now: SystemTime) -> Vec<ProviderRateLimitWindow> {
    windows(
        headers,
        now,
        &[
            WindowHeaders {
                kind: RateLimitWindowKind::Requests,
                limit: "x-ratelimit-limit-requests",
                remaining: "x-ratelimit-remaining-requests",
                reset: "x-ratelimit-reset-requests",
            },
            WindowHeaders {
                kind: RateLimitWindowKind::Tokens,
                limit: "x-ratelimit-limit-tokens",
                remaining: "x-ratelimit-remaining-tokens",
                reset: "x-ratelimit-reset-tokens",
            },
            WindowHeaders {
                kind: RateLimitWindowKind::ProjectTokens,
                limit: "x-ratelimit-limit-project-tokens",
                remaining: "x-ratelimit-remaining-project-tokens",
                reset: "x-ratelimit-reset-project-tokens",
            },
        ],
        parse_openai_reset,
    )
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

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "The public snapshot contract is f32, so a validated normalized fraction is intentionally converted to its display precision."
)]
fn normalized_used_fraction(limit: u64, remaining: u64) -> Option<f32> {
    if limit == 0 || remaining > limit {
        return None;
    }
    Some(((limit - remaining) as f64 / limit as f64).clamp(0.0, 1.0) as f32)
}

fn header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

fn parse_openai_reset(value: &str, now: SystemTime) -> Option<u64> {
    let mut remaining = value;
    let mut millis = 0_u128;
    while !remaining.is_empty() {
        let digit_count = remaining.bytes().take_while(u8::is_ascii_digit).count();
        if digit_count == 0 {
            return None;
        }
        let amount = remaining[..digit_count].parse::<u128>().ok()?;
        remaining = &remaining[digit_count..];
        let (unit, multiplier) = if let Some(rest) = remaining.strip_prefix("ms") {
            (rest, 1_u128)
        } else if let Some(rest) = remaining.strip_prefix('s') {
            (rest, 1_000)
        } else if let Some(rest) = remaining.strip_prefix('m') {
            (rest, 60_000)
        } else {
            let rest = remaining.strip_prefix('h')?;
            (rest, 3_600_000)
        };
        millis = millis.checked_add(amount.checked_mul(multiplier)?)?;
        remaining = unit;
    }
    let seconds = millis.div_ceil(1_000);
    let duration = Duration::from_secs(u64::try_from(seconds).ok()?);
    unix_seconds(now.checked_add(duration)?)
}

fn parse_anthropic_reset(value: &str, _now: SystemTime) -> Option<u64> {
    let timestamp = DateTime::parse_from_rfc3339(value).ok()?.timestamp();
    u64::try_from(timestamp).ok()
}

fn unix_seconds(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

#[cfg(test)]
mod tests {
    use super::{anthropic_windows, openai_windows};
    use crate::RateLimitWindowKind;
    use reqwest::header::{HeaderMap, HeaderValue};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn openai_headers_produce_request_and_token_windows_with_reset_times() {
        let headers = headers(&[
            ("x-ratelimit-limit-requests", "100"),
            ("x-ratelimit-remaining-requests", "25"),
            ("x-ratelimit-reset-requests", "1s"),
            ("x-ratelimit-limit-tokens", "1000"),
            ("x-ratelimit-remaining-tokens", "800"),
            ("x-ratelimit-reset-tokens", "1m0s"),
        ]);

        let headers = with_headers(
            headers,
            &[
                ("x-ratelimit-limit-project-tokens", "500"),
                ("x-ratelimit-remaining-project-tokens", "250"),
                ("x-ratelimit-reset-project-tokens", "3s"),
            ],
        );
        let windows = openai_windows(&headers, UNIX_EPOCH + Duration::from_secs(10));

        assert_eq!(windows[0].kind, RateLimitWindowKind::Requests);
        assert_eq!(windows[0].used_fraction, Some(0.75));
        assert_eq!(windows[0].resets_at_unix_seconds, Some(11));
        assert_eq!(windows[1].kind, RateLimitWindowKind::Tokens);
        assert_eq!(windows[1].used_fraction, Some(0.2));
        assert_eq!(windows[1].resets_at_unix_seconds, Some(70));
        assert_eq!(windows[2].kind, RateLimitWindowKind::ProjectTokens);
        assert_eq!(windows[2].used_fraction, Some(0.5));
        assert_eq!(windows[2].resets_at_unix_seconds, Some(13));
    }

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
                    chrono::DateTime::parse_from_rfc3339("2026-10-24T10:00:00Z")
                        .unwrap()
                        .timestamp(),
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
            ("x-ratelimit-limit-requests", "0"),
            ("x-ratelimit-remaining-requests", "1"),
            ("x-ratelimit-reset-requests", "later"),
        ]);

        let windows = openai_windows(&headers, UNIX_EPOCH);

        assert_eq!(windows[0].used_fraction, None);
        assert_eq!(windows[0].resets_at_unix_seconds, None);
        assert_eq!(windows[1].used_fraction, None);
        assert_eq!(windows[1].resets_at_unix_seconds, None);
        assert_eq!(super::parse_openai_reset("1m0s", UNIX_EPOCH), Some(60));
        assert_eq!(super::parse_openai_reset("1x", UNIX_EPOCH), None);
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

    fn with_headers(mut headers: HeaderMap, values: &[(&str, &str)]) -> HeaderMap {
        for (name, value) in values {
            headers.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }
}
