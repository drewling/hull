use gpui::{
    FontWeight, Hsla, IntoElement, PathBuilder, SharedString, canvas, point, prelude::*, px,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use hull_runtime::ProviderUsageSnapshot;

use crate::theme::{CONTROL_RADIUS, Theme, spacing};

const WARNING_THRESHOLD: f32 = 0.8;
const ERROR_THRESHOLD: f32 = 0.95;
const CHIP_HEIGHT: f32 = 24.0;
const CHIP_PADDING_X: f32 = 6.0;
const RING_SIZE: f32 = 16.0;
const RING_STROKE: f32 = 1.8;
const RING_RADIUS: f32 = 6.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderUsage {
    pub id: String,
    pub name: String,
    pub used_fraction: Option<f32>,
    pub windows: Vec<UsageWindow>,
    pub plan_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsageWindow {
    pub label: String,
    pub used_fraction: Option<f32>,
    pub resets_at_unix_seconds: Option<u64>,
}

/// Collapse response windows and routes to one compact indicator per signed-in provider.
/// The highest valid observed fraction is the most conservative summary. Missing and
/// non-finite values remain unknown instead of being treated as zero.
pub fn group_by_provider(
    records: impl IntoIterator<Item = (String, String, Option<f32>)>,
) -> Vec<ProviderUsage> {
    let mut providers: Vec<ProviderUsage> = Vec::new();
    for (id, name, fraction) in records {
        let fraction = fraction
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0.0, 1.0));
        if let Some(provider) = providers.iter_mut().find(|provider| provider.id == id) {
            if let Some(fraction) = fraction {
                provider.used_fraction = Some(
                    provider
                        .used_fraction
                        .map_or(fraction, |current| current.max(fraction)),
                );
            }
        } else {
            providers.push(ProviderUsage {
                id,
                name,
                used_fraction: fraction,
                windows: Vec::new(),
                plan_name: None,
            });
        }
    }
    providers
}

/// Summarize the observed response rate-limit windows for each signed-in provider.
/// Plan names and billing quotas are intentionally not used by this indicator.
#[must_use]
pub fn from_snapshots(snapshots: &[ProviderUsageSnapshot]) -> Vec<ProviderUsage> {
    let mut providers = group_by_provider(snapshots.iter().flat_map(|snapshot| {
        let id = snapshot.provider_id.as_str().to_owned();
        let name = snapshot.provider_name.clone();
        if snapshot.windows.is_empty() {
            vec![(id, name, None)]
        } else {
            snapshot
                .windows
                .iter()
                .map(|window| (id.clone(), name.clone(), window.used_fraction))
                .collect()
        }
    }));
    for snapshot in snapshots {
        if let Some(provider) = providers
            .iter_mut()
            .find(|provider| provider.id == snapshot.provider_id.as_str())
        {
            provider.plan_name = provider.plan_name.clone().or(snapshot.plan_name.clone());
            provider
                .windows
                .extend(snapshot.windows.iter().map(|window| UsageWindow {
                    label: window.label.clone(),
                    used_fraction: window.used_fraction,
                    resets_at_unix_seconds: window.resets_at_unix_seconds,
                }));
        }
    }
    providers
}

fn usage_tooltip(name: &str, fraction: Option<f32>) -> String {
    match fraction {
        Some(value) => format!(
            "Observed OAuth response rate-limit usage: {} {:.0}%. Not subscription quota.",
            name,
            value * 100.0
        ),
        None => "Usage not reported".to_owned(),
    }
}

fn ring_color(fraction: f32, theme: &Theme) -> Hsla {
    if fraction >= ERROR_THRESHOLD {
        theme.status_error.into()
    } else if fraction >= WARNING_THRESHOLD {
        theme.status_waiting.into()
    } else {
        theme.accent.into()
    }
}

#[must_use]
pub fn provider_chip(provider: &ProviderUsage, theme: &Theme) -> impl IntoElement {
    let fraction = provider
        .used_fraction
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 1.0));
    let label = fraction.map_or_else(|| "–".to_owned(), |value| format!("{:.0}%", value * 100.0));
    let color = fraction.map_or(theme.text_faint.into(), |value| ring_color(value, theme));
    let tooltip = usage_tooltip(&provider.name, fraction);

    let menu_plan = provider.plan_name.clone();
    let menu_windows = provider
        .windows
        .iter()
        .map(|window| {
            let value = window
                .used_fraction
                .filter(|value| value.is_finite())
                .map_or_else(
                    || "Unknown".to_owned(),
                    |value| format!("{:.0}%", value.clamp(0.0, 1.0) * 100.0),
                );
            let reset = window
                .resets_at_unix_seconds
                .and_then(|seconds| i64::try_from(seconds).ok())
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
                .map(|time| format!(" · resets {}", time.format("%l:%M %p").to_string().trim()));
            format!("{}: {}{}", window.label, value, reset.unwrap_or_default())
        })
        .collect::<Vec<_>>();
    Button::new(SharedString::from(format!(
        "provider-usage-{}",
        provider.id
    )))
    .ghost()
    .flex_none()
    .flex()
    .items_center()
    .gap(px(5.0))
    .h(px(CHIP_HEIGHT))
    .px(px(CHIP_PADDING_X))
    .rounded(px(CONTROL_RADIUS))
    .text_size(px(11.0))
    .font_weight(FontWeight::MEDIUM)
    .text_color(theme.text_muted)
    .tooltip(tooltip)
    .child(
        h_flex()
            .items_center()
            .gap(px(spacing::XXS))
            .child(usage_ring(fraction.unwrap_or(0.0), color, theme))
            .child(format!("{} {label}", provider.name)),
    )
    .dropdown_menu_with_anchor(gpui::Anchor::TopLeft, move |mut menu, _, _| {
        if let Some(plan) = &menu_plan {
            menu = menu.item(PopupMenuItem::new(format!("Plan: {plan}")).disabled(true));
        }
        for window in &menu_windows {
            menu = menu.item(PopupMenuItem::new(window.clone()).disabled(true));
        }
        menu
    })
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn usage_ring(fraction: f32, color: Hsla, theme: &Theme) -> impl IntoElement {
    let track = theme.text_faint.opacity(0.25);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let center = bounds.center();
            let mut paint_arc = |portion: f32, stroke: Hsla| {
                if portion <= 0.0 {
                    return;
                }
                let steps = (64.0 * portion).ceil().max(2.0) as usize;
                let mut path = PathBuilder::stroke(px(RING_STROKE));
                for index in 0..=steps {
                    let angle = -std::f32::consts::FRAC_PI_2
                        + std::f32::consts::TAU * portion * index as f32 / steps as f32;
                    let position = point(
                        center.x + px(RING_RADIUS * angle.cos()),
                        center.y + px(RING_RADIUS * angle.sin()),
                    );
                    if index == 0 {
                        path.move_to(position);
                    } else {
                        path.line_to(position);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, stroke);
                }
            };
            paint_arc(1.0, track.into());
            paint_arc(fraction.clamp(0.0, 1.0), color);
        },
    )
    .size(px(RING_SIZE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_connected_provider_routes_and_windows_without_zero_filling_unknowns() {
        let providers = group_by_provider([
            ("anthropic".into(), "Claude".into(), None),
            ("openai".into(), "OpenAI".into(), Some(0.42)),
            ("anthropic".into(), "Claude".into(), Some(0.81)),
            ("openai".into(), "OpenAI".into(), Some(0.20)),
        ]);

        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0].name, "Claude");
        assert_eq!(providers[0].used_fraction, Some(0.81));
        assert_eq!(providers[1].used_fraction, Some(0.42));
        assert_eq!(
            group_by_provider([("signed-in".into(), "Provider".into(), None)])[0].used_fraction,
            None
        );
    }

    #[test]
    fn invalid_fractions_stay_unknown_and_thresholds_are_inclusive() {
        let providers = group_by_provider([
            ("nan".into(), "NaN".into(), Some(f32::NAN)),
            ("warning".into(), "Warning".into(), Some(WARNING_THRESHOLD)),
            ("error".into(), "Error".into(), Some(ERROR_THRESHOLD)),
        ]);

        assert_eq!(providers[0].used_fraction, None);
        assert_eq!(
            ring_color(
                WARNING_THRESHOLD,
                &Theme::for_appearance(gpui::WindowAppearance::Light, false,)
            ),
            Theme::for_appearance(gpui::WindowAppearance::Light, false)
                .status_waiting
                .into()
        );
        assert_eq!(
            ring_color(
                ERROR_THRESHOLD,
                &Theme::for_appearance(gpui::WindowAppearance::Light, false,)
            ),
            Theme::for_appearance(gpui::WindowAppearance::Light, false)
                .status_error
                .into()
        );
        assert_eq!(
            ring_color(
                0.79,
                &Theme::for_appearance(gpui::WindowAppearance::Light, false,)
            ),
            Theme::for_appearance(gpui::WindowAppearance::Light, false)
                .accent
                .into()
        );
    }

    #[test]
    fn unknown_tooltip_does_not_invent_usage_and_known_tooltip_disclaims_quota() {
        assert_eq!(usage_tooltip("Claude", None), "Usage not reported");
        assert_eq!(
            usage_tooltip("Claude", Some(0.42)),
            "Observed OAuth response rate-limit usage: Claude 42%. Not subscription quota."
        );
        assert_eq!(
            Some(0.42).map(|value| format!("{:.0}%", value * 100.0)),
            Some("42%".to_owned())
        );
    }
}
