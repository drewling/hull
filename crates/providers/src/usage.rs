//! What a Claude or `ChatGPT` subscription has left, as the provider reports it.
//!
//! Neither endpoint is a documented public API: they are the ones Claude Code and Codex read for
//! their own limit displays. Anything missing or unexpected is an error, never a zero.

use hull_core::Timestamp;
use serde_json::Value;

use crate::ProviderError;

/// One limit window, such as the five-hour session or the week.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageWindow {
    pub name: String,
    /// Share of the window still available, 0 to 100.
    pub remaining: u8,
    pub resets_at: Option<Timestamp>,
}

/// One subscription's limits as last reported.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanUsage {
    pub plan: Option<String>,
    pub windows: Vec<UsageWindow>,
}

/// Percent used, as a whole share still available. Partly used never reads as untouched.
fn remaining(used: f64) -> Option<u8> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0 to 100 and already whole"
    )]
    (used.is_finite() && used >= 0.0).then(|| (100.0 - used.ceil().min(100.0)) as u8)
}

/// Claude's `five_hour`, `seven_day` and per-model weekly windows.
pub(crate) fn parse_anthropic(value: &Value) -> Result<PlanUsage, ProviderError> {
    let windows: Vec<_> = [
        ("five_hour", "5-hour"),
        ("seven_day", "Weekly"),
        ("seven_day_opus", "Weekly, Opus"),
        ("seven_day_sonnet", "Weekly, Sonnet"),
    ]
    .into_iter()
    .filter_map(|(key, name)| {
        let window = value.get(key)?;
        Some(UsageWindow {
            name: name.to_owned(),
            remaining: remaining(window.get("utilization")?.as_f64()?)?,
            resets_at: window
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(|at| at.parse::<jiff::Timestamp>().ok())
                .and_then(Timestamp::from_utc),
        })
    })
    .collect();
    if windows.is_empty() {
        return Err(ProviderError::Protocol);
    }
    Ok(PlanUsage {
        plan: None,
        windows,
    })
}

/// `ChatGPT`'s primary and secondary windows, named by their length.
pub(crate) fn parse_chatgpt(value: &Value) -> Result<PlanUsage, ProviderError> {
    let windows: Vec<_> = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| {
            let window = value.pointer(&format!("/rate_limit/{key}"))?;
            let seconds = window.get("limit_window_seconds").and_then(Value::as_u64);
            Some(UsageWindow {
                name: match seconds {
                    Some(604_800) => "Weekly".to_owned(),
                    Some(seconds) if seconds >= 86_400 => format!("{}-day", seconds / 86_400),
                    Some(seconds) if seconds >= 3_600 => format!("{}-hour", seconds / 3_600),
                    _ => "Current".to_owned(),
                },
                remaining: remaining(window.get("used_percent")?.as_f64()?)?,
                resets_at: window
                    .get("reset_at")
                    .and_then(Value::as_i64)
                    .and_then(|at| jiff::Timestamp::from_second(at).ok())
                    .and_then(Timestamp::from_utc),
            })
        })
        .collect();
    if windows.is_empty() {
        return Err(ProviderError::Protocol);
    }
    let plan = value
        .get("plan_type")
        .and_then(Value::as_str)
        .filter(|plan| {
            !plan.is_empty()
                && plan.len() <= 32
                && plan.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(|plan| {
            let mut name = plan.replace('_', " ");
            name[..1].make_ascii_uppercase();
            name
        });
    Ok(PlanUsage { plan, windows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_windows_keep_their_reset_and_a_missing_reading_is_never_zero() {
        let claude = serde_json::json!({
            "five_hour": {"utilization": 81.4, "resets_at": "2026-12-30T18:00:00.000000+00:00"},
            "seven_day": {"utilization": 100, "resets_at": null},
            "seven_day_opus": null,
        });
        let usage = parse_anthropic(&claude).unwrap();
        let shown: Vec<_> = usage
            .windows
            .iter()
            .map(|w| (w.name.as_str(), w.remaining, w.resets_at.is_some()))
            .collect();
        assert_eq!(shown, [("5-hour", 18, true), ("Weekly", 0, false)]);

        let chatgpt = serde_json::json!({
            "plan_type": "pro",
            "rate_limit": {
                "primary_window": {"used_percent": 0, "limit_window_seconds": 18000, "reset_at": 1_798_650_000},
                "secondary_window": {"used_percent": 0.2, "limit_window_seconds": 604_800},
            },
        });
        let weekly_only = serde_json::json!({"rate_limit": {
            "primary_window": {"used_percent": 0, "limit_window_seconds": 604_800},
            "secondary_window": null,
        }});
        assert_eq!(parse_chatgpt(&weekly_only).unwrap().windows.len(), 1);
        let mut unnamed = weekly_only;
        unnamed["plan_type"] = "".into();
        assert_eq!(parse_chatgpt(&unnamed).unwrap().plan, None);
        let usage = parse_chatgpt(&chatgpt).unwrap();
        assert_eq!(usage.plan.as_deref(), Some("Pro"));
        let shown: Vec<_> = usage
            .windows
            .iter()
            .map(|w| (w.name.as_str(), w.remaining))
            .collect();
        assert_eq!(shown, [("5-hour", 100), ("Weekly", 99)]);

        for unknown in [
            serde_json::json!({}),
            serde_json::json!({"rate_limit": null, "five_hour": {"resets_at": null}}),
        ] {
            assert!(parse_anthropic(&unknown).is_err());
            assert!(parse_chatgpt(&unknown).is_err());
        }
    }
}
