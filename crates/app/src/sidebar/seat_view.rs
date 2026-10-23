//! Read-only, axis-preserving seat detail projection and state popover.
//!
//! The projection is pure: it never owns runtime handles, starts reads, or infers
//! human control from delivery state. The trigger and panel use gpui-component's
//! Button and Popover, so keyboard activation and dismissal follow the toolkit.

use gpui::{Div, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{button::Button, popover::Popover};
use hull_core::seat_view::{
    AttentionReason, DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity,
    QuiescenceState, SeatAttention, SeatControlReason, SeatLifecycleState, SeatUsage, SeatView,
    SeatViewSnapshot, UsageCoverage, ViewAvailability,
};
use hull_core::{CostAmount, Timestamp, UsageStatus};

/// One independently reported state axis. Values are never combined into a badge.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AxisLine {
    pub label: &'static str,
    pub value: String,
}

/// Copy and display values for one selected seat. Kept independent from GPUI
/// state so every word can be checked without a running application.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatDetailModel {
    pub id: String,
    pub name: String,
    pub pod: String,
    pub model: String,
    pub status: String,
    pub unknown_reason: Option<String>,
    pub task_line: Option<String>,
    pub freshness_line: Option<String>,
    pub cost: String,
    pub axes: Vec<AxisLine>,
}

impl SeatDetailModel {
    /// Projects one seat and the coherent snapshot timestamp into U4 display copy.
    #[must_use]
    pub fn from_snapshot(snapshot: &SeatViewSnapshot, seat: &SeatView, now: Timestamp) -> Self {
        let (status, unknown_reason) = row_status(seat);
        let task_line = match &seat.current_task {
            ViewAvailability::Available(Some(task)) => Some(format!("Working on: {}", task.title)),
            _ => None,
        };
        let age_seconds = now
            .as_utc()
            .signed_duration_since(snapshot.observed_at.as_utc())
            .num_seconds()
            .max(0);
        let is_stale = status == "Stale";
        let freshness_line = (age_seconds > 10 || is_stale)
            .then(|| format!("updated {} ago", relative_age(age_seconds)));

        Self {
            id: seat.seat.to_string(),
            name: seat.display_name.clone(),
            pod: availability(&seat.pod, |pod| {
                pod.map_or_else(|| "Ungrouped".to_owned(), |value| format!("Pod {value}"))
            }),
            model: availability(&seat.route_label, |route| {
                route.clone().unwrap_or_else(|| "no model set".to_owned())
            }),
            status,
            unknown_reason,
            task_line,
            freshness_line,
            cost: usage_cost(&seat.usage),
            axes: state_axes(seat, snapshot.observed_at),
        }
    }
}

/// A status mark is deliberately not included here. The roster owns the mark;
/// this function supplies the single primary status word and its explanation.
#[must_use]
pub fn row_status(seat: &SeatView) -> (String, Option<String>) {
    match seat.attention {
        SeatAttention::NeedsAttention { reason } => (attention_word(reason).to_owned(), None),
        SeatAttention::Unknown => ("Unknown".to_owned(), Some("attention unknown".to_owned())),
        SeatAttention::None => match &seat.current_run {
            ViewAvailability::Available(Some(_)) => ("Running".to_owned(), None),
            ViewAvailability::Available(None) => match &seat.current_task {
                ViewAvailability::Available(None) => match seat.lifecycle {
                    ViewAvailability::Available(
                        SeatLifecycleState::Awake
                        | SeatLifecycleState::IdlePending
                        | SeatLifecycleState::Dormant,
                    ) => ("Idle".to_owned(), None),
                    _ => (
                        "Unknown".to_owned(),
                        Some(availability_words(&seat.lifecycle).to_owned()),
                    ),
                },
                ViewAvailability::Available(Some(_)) => (
                    "Unknown".to_owned(),
                    Some("task exists without a known run".to_owned()),
                ),
                _ => (
                    "Unknown".to_owned(),
                    Some(format!("task {}", availability_words(&seat.current_task))),
                ),
            },
            _ => (
                "Unknown".to_owned(),
                Some(format!("run {}", availability_words(&seat.current_run))),
            ),
        },
    }
}

/// Every U4 state dimension is emitted as its own line in stable contract order.
#[must_use]
pub fn state_axes(seat: &SeatView, observed_at: Timestamp) -> Vec<AxisLine> {
    let mut lines = vec![
        AxisLine {
            label: "Lifecycle",
            value: availability(&seat.lifecycle, |state| match state {
                SeatLifecycleState::Awake => "Awake".to_owned(),
                SeatLifecycleState::IdlePending => "Going idle".to_owned(),
                SeatLifecycleState::Dormant => "Dormant".to_owned(),
            }),
        },
        AxisLine {
            label: "Attention",
            value: match seat.attention {
                SeatAttention::None => "Nothing needs you".to_owned(),
                SeatAttention::NeedsAttention { reason } => attention_word(reason).to_owned(),
                SeatAttention::Unknown => "unknown".to_owned(),
            },
        },
        AxisLine {
            label: "Run",
            value: availability(&seat.current_run, |run| {
                run.map_or_else(|| "No run".to_owned(), |_| "Running".to_owned())
            }),
        },
        AxisLine {
            label: "Task",
            value: availability(&seat.current_task, |task| {
                task.as_ref()
                    .map_or_else(|| "No task".to_owned(), |task| task.title.clone())
            }),
        },
        AxisLine {
            label: "Delivery",
            value: availability(&seat.delivery.desired_policy, |policy| match policy {
                DeliveryPolicy::Automatic => "Automatic".to_owned(),
                DeliveryPolicy::Paused => "Paused".to_owned(),
            }),
        },
        AxisLine {
            label: "Automatic messages",
            value: match seat.delivery.effective_guard {
                DeliveryGuardState::Open => "Go through".to_owned(),
                DeliveryGuardState::Protected => "Held".to_owned(),
                DeliveryGuardState::Pending => "Holding…".to_owned(),
                DeliveryGuardState::Blocked => format!(
                    "Can't hold: {}",
                    seat.delivery
                        .reason
                        .map_or_else(|| "reason unavailable".to_owned(), control_reason_word)
                ),
                DeliveryGuardState::Unknown => "unknown".to_owned(),
                DeliveryGuardState::Unsupported => "not supported for this seat".to_owned(),
            },
        },
        AxisLine {
            label: "Execution",
            value: match seat.delivery.execution {
                ExecutionState::Idle => "Idle".to_owned(),
                ExecutionState::Active => "Active".to_owned(),
                ExecutionState::Stopping => "Stopping".to_owned(),
                ExecutionState::Unknown => "unknown".to_owned(),
                ExecutionState::Unsupported => "not supported for this seat".to_owned(),
            },
        },
        AxisLine {
            label: "Safe point",
            value: match seat.delivery.quiescence {
                QuiescenceState::Quiescent => "Reached".to_owned(),
                QuiescenceState::Pending => "Waiting for a safe point".to_owned(),
                QuiescenceState::Blocked => format!(
                    "Can't reach one: {}",
                    seat.delivery
                        .reason
                        .map_or_else(|| "reason unavailable".to_owned(), control_reason_word)
                ),
                QuiescenceState::Unknown => "unknown".to_owned(),
                QuiescenceState::Unsupported => "not supported for this seat".to_owned(),
            },
        },
        AxisLine {
            label: "Held messages",
            value: availability(&seat.delivery.held_delivery_count, |count| match count {
                0 => "None held".to_owned(),
                1 => "1 held".to_owned(),
                count => format!("{count} held"),
            }),
        },
        AxisLine {
            label: "Occupant",
            value: availability(&seat.generation, |generation| {
                generation.map_or_else(
                    || "No occupant".to_owned(),
                    |value| format!("Occupant {}", value.get()),
                )
            }),
        },
        AxisLine {
            label: "Last active",
            value: match seat.last_activity {
                LastActivity::NeverActive => "Never active".to_owned(),
                LastActivity::At(at) => format_timestamp(at),
                LastActivity::Unknown => "unknown".to_owned(),
            },
        },
    ];
    lines.push(AxisLine {
        label: "Updated",
        value: format_timestamp(observed_at),
    });
    lines.push(AxisLine {
        label: "Usage",
        value: usage_summary(&seat.usage),
    });
    lines
}

/// Renders the state trigger and an independently labeled read-only axis list.
/// The host view can place this beside the seat's controls without granting the
/// popover any mutation capability.
pub fn state_popover(model: &SeatDetailModel) -> impl IntoElement {
    let axes = model.axes.clone();
    let mut trigger =
        Button::new(format!("seat-state-trigger-{}", model.id)).label(model.status.clone());
    if let Some(reason) = &model.unknown_reason {
        let accessible = format!("{}, status unknown because {}", model.name, reason);
        trigger = trigger
            .tooltip(accessible.clone())
            .accessibility_label(accessible);
    }
    Popover::new(format!("seat-state-{}", model.id))
        .w(px(320.))
        .trigger(trigger)
        .child(
            div().flex().flex_col().gap(px(8.)).children(
                axes.into_iter()
                    .map(|line| axis_row(line.label, line.value)),
            ),
        )
}

/// Header/content fragment for a detail surface. This is a leaf element, not a
/// Runtime reader; callers pass a coherent snapshot projection.
pub fn detail_header(model: &SeatDetailModel) -> Div {
    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(div().text_lg().child(model.name.clone()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(state_popover(model))
                        .child(div().child(model.cost.clone())),
                ),
        )
        .child(
            div()
                .text_sm()
                .child(format!("{} · {}", model.pod, model.model)),
        );
    if let Some(task) = &model.task_line {
        content = content.child(div().text_sm().child(task.clone()));
    }
    if let Some(freshness) = &model.freshness_line {
        content = content.child(div().text_sm().child(freshness.clone()));
    }
    content
}

fn axis_row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(div().w(px(112.)).text_sm().child(label))
        .child(div().flex_1().text_sm().child(value))
}

fn availability<T>(value: &ViewAvailability<T>, render: impl FnOnce(&T) -> String) -> String {
    match value {
        ViewAvailability::Available(value) => render(value),
        ViewAvailability::Unavailable => "not available".to_owned(),
        ViewAvailability::Unsupported => "not supported for this seat".to_owned(),
        ViewAvailability::Unknown => "unknown".to_owned(),
    }
}

fn availability_words<T>(value: &ViewAvailability<T>) -> &'static str {
    match value {
        ViewAvailability::Available(_) => "available",
        ViewAvailability::Unavailable => "not available",
        ViewAvailability::Unsupported => "not supported for this seat",
        ViewAvailability::Unknown => "unknown",
    }
}

fn attention_word(reason: AttentionReason) -> &'static str {
    match reason {
        AttentionReason::Waiting | AttentionReason::Blocked => "Waiting",
        AttentionReason::Failed => "Failed",
        AttentionReason::Stale => "Stale",
    }
}

fn control_reason_word(reason: SeatControlReason) -> String {
    match reason {
        SeatControlReason::DeliveryInFlight => "a message is being delivered",
        SeatControlReason::ExecutionInFlight => "the seat is mid-run",
        SeatControlReason::UncancellableOperation => "a step that can't be stopped is running",
        SeatControlReason::StaleGeneration => "the seat was restarted",
        SeatControlReason::StoreUnavailable => "Hull's store isn't reachable",
        SeatControlReason::UnsupportedOperation => "this seat doesn't support it",
    }
    .to_owned()
}

fn usage_cost(usage: &ViewAvailability<SeatUsage>) -> String {
    let ViewAvailability::Available(usage) = usage else {
        return "cost unavailable".to_owned();
    };
    usage_cost_available(usage)
}

fn usage_cost_available(usage: &SeatUsage) -> String {
    if usage.status == UsageStatus::Unknown
        || usage.cost_coverage == UsageCoverage::Unknown
        || usage.costs.is_empty()
    {
        return "cost unavailable".to_owned();
    }
    let amounts = usage
        .costs
        .iter()
        .map(|cost| format_cost(cost, usage.status, usage.cost_coverage))
        .collect::<Vec<_>>()
        .join(" + ");
    if usage.cost_coverage == UsageCoverage::Partial {
        format!("at least {amounts}")
    } else {
        amounts
    }
}

fn format_cost(cost: &CostAmount, status: UsageStatus, coverage: UsageCoverage) -> String {
    let cents = cost.micros.saturating_add(5_000) / 10_000;
    let value = if cost.micros > 0 && cents == 0 {
        "< 0.01".to_owned()
    } else {
        format!("{}.{:02}", cents / 100, cents % 100)
    };
    let symbol = match cost.currency.as_str() {
        "USD" => "$".to_owned(),
        "EUR" => "€".to_owned(),
        "GBP" => "£".to_owned(),
        currency => format!("{currency} "),
    };
    let amount = format!("{symbol}{value}");
    match (status, coverage) {
        (_, UsageCoverage::Partial) => amount,
        (UsageStatus::Estimated, UsageCoverage::Complete) => format!("≈ {amount} est."),
        _ => amount,
    }
}

fn usage_summary(usage: &ViewAvailability<SeatUsage>) -> String {
    let ViewAvailability::Available(usage) = usage else {
        return format!("{}; tokens unavailable", availability_words(usage));
    };
    let cost = usage_cost_available(usage);
    let tokens = match (usage.tokens, usage.token_coverage) {
        (Some(tokens), UsageCoverage::Complete) => format!(
            "{} tokens",
            compact_count(tokens.input.saturating_add(tokens.output))
        ),
        (Some(tokens), UsageCoverage::Partial) => format!(
            "at least {} tokens",
            compact_count(tokens.input.saturating_add(tokens.output))
        ),
        _ => "tokens unavailable".to_owned(),
    };
    format!("{cost}; {tokens}")
}

fn compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        format_one_decimal(count, 1_000_000, "m")
    } else if count >= 1_000 {
        format_one_decimal(count, 1_000, "k")
    } else {
        count.to_string()
    }
}

fn format_one_decimal(value: u64, scale: u64, suffix: &str) -> String {
    let tenths = value.saturating_mul(10).saturating_add(scale / 2) / scale;
    format!("{}.{:01}{suffix}", tenths / 10, tenths % 10)
}

fn relative_age(seconds: i64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3_600)
    } else {
        format!("{}d", seconds / 86_400)
    }
}

fn format_timestamp(timestamp: Timestamp) -> String {
    timestamp.as_utc().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::CurrencyCode;

    fn cost(micros: u64, currency: &str) -> CostAmount {
        CostAmount {
            micros,
            currency: CurrencyCode::new(currency).expect("test currency is valid"),
        }
    }

    #[test]
    fn unavailable_values_are_never_blank() {
        assert_eq!(
            availability::<()>(&ViewAvailability::Unavailable, |_| unreachable!()),
            "not available"
        );
        assert_eq!(
            availability::<()>(&ViewAvailability::Unsupported, |_| unreachable!()),
            "not supported for this seat"
        );
        assert_eq!(
            availability::<()>(&ViewAvailability::Unknown, |_| unreachable!()),
            "unknown"
        );
    }

    #[test]
    fn ages_are_compact_and_future_timestamps_do_not_go_negative() {
        assert_eq!(relative_age(0), "0s");
        assert_eq!(relative_age(59), "59s");
        assert_eq!(relative_age(3_600), "1h");
    }

    #[test]
    fn compact_counts_round_to_one_decimal() {
        assert_eq!(compact_count(12_400), "12.4k");
        assert_eq!(compact_count(1_234_567), "1.2m");
        assert_eq!(compact_count(832), "832");
    }

    #[test]
    fn costs_preserve_exact_estimated_partial_and_sub_cent_meaning() {
        assert_eq!(
            format_cost(
                &cost(420_000, "USD"),
                UsageStatus::ProviderReported,
                UsageCoverage::Complete
            ),
            "$0.42"
        );
        assert_eq!(
            format_cost(
                &cost(420_000, "USD"),
                UsageStatus::Estimated,
                UsageCoverage::Complete
            ),
            "≈ $0.42 est."
        );
        assert_eq!(
            format_cost(
                &cost(420_000, "USD"),
                UsageStatus::ProviderReported,
                UsageCoverage::Partial
            ),
            "$0.42"
        );
        assert_eq!(
            format_cost(
                &cost(2_000, "USD"),
                UsageStatus::ProviderReported,
                UsageCoverage::Complete
            ),
            "< $0.01"
        );
        assert_eq!(
            format_cost(
                &cost(0, "EUR"),
                UsageStatus::ProviderReported,
                UsageCoverage::Complete
            ),
            "€0.00"
        );
    }
}
