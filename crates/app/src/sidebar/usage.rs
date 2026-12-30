//! What each signed-in subscription has left, above the sidebar footer: one row per account and
//! its limits in a card on hover or keyboard focus.

use std::time::Duration;

use gpui::{
    Anchor, Context, Div, IntoElement, ParentElement as _, Rgba, Styled as _, Window, div,
    prelude::{FluentBuilder as _, InteractiveElement as _},
    px,
};
use gpui_component::{Icon, progress::Progress};
use hull_core::Timestamp;
use hull_runtime::{HostProviderRouteSettings, RouteId, SubscriptionUsage, auth::AuthProvider};

use super::Sidebar;
use super::nav::{Morph, NavItem};
use crate::components::MenuStyle as _;
use crate::runtime_data::RuntimeHostData;
use crate::theme::{ActiveHullTheme as _, META_SIZE, Theme, spacing};

/// How often the runtime is asked. It only asks a provider once its own reading is old.
const POLL: Duration = Duration::from_secs(15);
const SLOTS: (f32, f32) = (32.0, super::SIDEBAR_ROW_HEIGHT);
const METER_HEIGHT: f32 = 3.0;
const WINDOW_METER_HEIGHT: f32 = 4.0;
/// A window with this share or less is nearly used up.
const LOW: u8 = 20;

/// The colour of a share that is running out or gone.
fn warning(left: u8, theme: Theme) -> Option<Rgba> {
    match left {
        0 => Some(theme.status_error),
        1..=LOW => Some(theme.status_waiting),
        _ => None,
    }
}

/// One signed-in subscription; `reading` is `None` until the first read returns.
#[derive(Clone, PartialEq)]
pub(super) struct Account {
    route: RouteId,
    provider: AuthProvider,
    /// Which of several accounts with the same provider this is.
    ordinal: Option<usize>,
    reading: Option<SubscriptionUsage>,
}

impl Account {
    fn name(&self) -> String {
        let provider = match self.provider {
            AuthProvider::Anthropic => "Claude",
            AuthProvider::OpenAi => "ChatGPT",
        };
        match self.ordinal {
            Some(ordinal) => format!("{provider} {ordinal}"),
            None => provider.to_owned(),
        }
    }

    fn mark(&self, theme: Theme) -> (&'static str, Rgba) {
        let provider = match self.provider {
            AuthProvider::Anthropic => "Anthropic",
            AuthProvider::OpenAi => "OpenAI",
        };
        crate::composer_pill::model_menu::provider_mark(provider, theme)
            .unwrap_or(("icons/plug.svg", theme.text_faint))
    }

    /// The share left in the most constrained window. `None` when nothing was ever reported,
    /// which is not the same as none left.
    fn remaining(&self) -> Option<u8> {
        let (usage, _) = self.reading.as_ref()?.usage.as_ref()?;
        usage.windows.iter().map(|window| window.remaining).min()
    }

    fn stale(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.problem.is_some())
    }

    fn summary(&self) -> String {
        match self.remaining() {
            Some(left) => format!("{} · {left}% left", self.name()),
            None if self.reading.is_none() => format!("{} · checking…", self.name()),
            None => format!("{} · unavailable", self.name()),
        }
    }

    /// The row's colour and its meter's: current figures warn when low, anything else is quiet.
    fn tones(&self, theme: Theme) -> (Option<Rgba>, Rgba) {
        match self.remaining() {
            Some(left) if !self.stale() => {
                let warning = warning(left, theme);
                (warning, warning.unwrap_or(theme.text_muted))
            }
            _ => (Some(theme.text_muted), theme.text_faint),
        }
    }

    /// The card's text, for the row's accessibility label.
    fn description(&self, now: Timestamp) -> String {
        let mut parts = vec![self.summary()];
        if let Some(reading) = &self.reading {
            if let Some((usage, _)) = &reading.usage {
                parts.extend(usage.windows.iter().map(|window| {
                    let reset = window
                        .resets_at
                        .and_then(|at| reset_label(at, now))
                        .map(|reset| format!(", {reset}"))
                        .unwrap_or_default();
                    format!("{}: {}% left{reset}", window.name, window.remaining)
                }));
            }
            parts.extend(reading.problem.clone());
            parts.push(checked_label(reading, now));
        }
        parts.join(". ")
    }
}

/// `Resets 4:30 PM`, with the weekday when it is not today. A reset already past says nothing.
fn reset_label(at: Timestamp, now: Timestamp) -> Option<String> {
    let zone = jiff::tz::TimeZone::system();
    let local = at.as_utc().to_zoned_datetime(zone.clone());
    let format = if local.date() == now.as_utc().to_zoned_datetime(zone).date() {
        "%-I:%M %p"
    } else {
        "%a %-I:%M %p"
    };
    (at > now).then(|| format!("Resets {}", local.strftime(format)))
}

/// When the figures on show were read, or else when the provider was last asked.
fn checked_label(reading: &SubscriptionUsage, now: Timestamp) -> String {
    let at = reading
        .usage
        .as_ref()
        .map_or(reading.checked, |(_, at)| *at);
    let zone = jiff::tz::TimeZone::system();
    format!(
        "Last checked {}",
        crate::format::message_time(at, now, &zone)
    )
}

/// One row per signed-in subscription, numbered where a provider has several.
fn accounts(settings: &HostProviderRouteSettings) -> Vec<Account> {
    let mut accounts: Vec<Account> = settings
        .subscriptions()
        .map(|(route, provider)| Account {
            route: route.clone(),
            provider,
            ordinal: None,
            reading: None,
        })
        .collect();
    for index in 0..accounts.len() {
        let provider = accounts[index].provider;
        let same = |account: &&Account| account.provider == provider;
        if accounts.iter().filter(same).count() > 1 {
            accounts[index].ordinal = Some(accounts[..index].iter().filter(same).count() + 1);
        }
    }
    accounts
}

impl Sidebar {
    /// A sign-in or connection changed: what is on show, or being read, may be another account's.
    pub(crate) fn restart_usage(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = self.data.clone() {
            self.follow_usage(data, cx);
            cx.notify();
        }
    }

    pub(super) fn follow_usage(&mut self, data: RuntimeHostData, cx: &mut Context<Self>) {
        self.plan_usage.clear();
        self.usage_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let accounts = data
                    .current_route_settings()
                    .map(|settings| accounts(&settings))
                    .unwrap_or_default();
                // Rows take their place at once; their figures follow.
                let shown = this.update(cx, |sidebar, cx| {
                    sidebar.show_accounts(accounts.clone(), cx);
                });
                if shown.is_err() {
                    break;
                }
                if !accounts.is_empty() {
                    let readings = data.plan_usage().await;
                    let shown = this.update(cx, |sidebar, cx| {
                        let read = accounts
                            .into_iter()
                            .map(|mut account| {
                                account.reading = readings
                                    .iter()
                                    .find(|reading| reading.route == account.route)
                                    .cloned();
                                account
                            })
                            .collect();
                        sidebar.set_plan_usage(read, cx);
                    });
                    if shown.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    /// Keeps the reading an account already has while the next one is fetched.
    fn show_accounts(&mut self, mut accounts: Vec<Account>, cx: &mut Context<Self>) {
        for account in &mut accounts {
            account.reading = self
                .plan_usage
                .iter()
                .find(|shown| shown.route == account.route)
                .and_then(|shown| shown.reading.clone());
        }
        self.set_plan_usage(accounts, cx);
    }

    fn set_plan_usage(&mut self, accounts: Vec<Account>, cx: &mut Context<Self>) {
        if self.plan_usage != accounts {
            self.plan_usage = accounts;
            cx.notify();
        }
    }
}

fn meter(id: String, account: &Account, width: f32, cx: &gpui::App) -> Option<Progress> {
    let left = account.remaining()?;
    Some(
        Progress::new(id)
            .value(f32::from(left))
            .color(account.tones(cx.hull_theme()).1)
            .w(px(width))
            .h(px(METER_HEIGHT)),
    )
}

pub(super) fn rows(
    accounts: &[Account],
    morph: Morph,
    panel_width: f32,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Option<Div> {
    if accounts.is_empty() {
        return None;
    }
    let now = Timestamp::now();
    let rows: Vec<_> = accounts
        .iter()
        .map(|account| row(account, morph, panel_width, now, window, cx))
        .collect();
    Some(
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .py(px(super::nav::lerp(
                spacing::XXS,
                spacing::XS,
                morph.progress,
            )))
            .children(rows),
    )
}

fn row(
    account: &Account,
    morph: Morph,
    panel_width: f32,
    now: Timestamp,
    window: &mut Window,
    cx: &mut gpui::App,
) -> impl IntoElement + use<> {
    let id = format!("plan-usage-{}", account.route.as_str());
    let focus = window
        .use_keyed_state(format!("{id}-focus"), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    let theme = cx.hull_theme();
    let (mark, mark_color) = account.mark(theme);
    let mut item = NavItem::new(
        gpui::ElementId::from(gpui::SharedString::from(id.clone())),
        Icon::default().path(mark),
        account.summary(),
        morph,
        SLOTS,
        SLOTS.1,
    )
    .icon_color(mark_color)
    .accessibility_label(account.description(now))
    .without_tooltip()
    .focus(&focus);
    if let Some(color) = account.tones(theme).0 {
        item = item.label_color(color);
    }
    let width = if panel_width <= super::SIDEBAR_MIN_WIDTH {
        24.
    } else {
        32.
    };
    if let Some(meter) = meter(format!("{id}-meter"), account, width, cx) {
        item = item.trailing(meter, super::SIDEBAR_TRAILING_INSET);
    }
    // The rail has no room beside the mark, so the meter sits under it.
    let rail_meter = meter(format!("{id}-rail-meter"), account, 16., cx)
        .filter(|_| morph.rail)
        .map(|meter| {
            div()
                .absolute()
                .bottom(px(3.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .opacity(1. - morph.progress)
                .child(meter)
        });
    let trigger = item
        .render()
        .relative()
        .when_some(rail_meter, gpui::ParentElement::child)
        .debug_selector({
            let id = id.clone();
            move || id
        });
    let account = account.clone();
    // The card opens beside the sidebar with its bottom level with the row's.
    let row_height = super::nav::lerp(SLOTS.0, SLOTS.1, morph.progress);
    gpui_kit::base::HoverCard::new(format!("{id}-card"))
        .anchor(Anchor::BottomLeft)
        .open_delay(Duration::ZERO)
        .close_delay(Duration::from_millis(150))
        .open_on_focus(&focus)
        .w_full()
        .trigger(trigger)
        .content(move |_, _, cx| {
            card(&account, now, cx)
                .relative()
                .left(px(panel_width))
                .top(px(row_height))
        })
}

fn card(account: &Account, now: Timestamp, cx: &gpui::App) -> gpui::Stateful<Div> {
    let theme = cx.hull_theme();
    let reading = account.reading.as_ref();
    let usage = reading.and_then(|reading| reading.usage.as_ref());
    let (mark, mark_color) = account.mark(theme);
    let quiet = |text: String| {
        div()
            .text_size(px(crate::theme::LABEL_SIZE))
            .text_color(theme.text_muted)
            .child(text)
    };
    let strong = || div().font_weight(gpui::FontWeight::SEMIBOLD);
    let title = div()
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .child(
            Icon::default()
                .path(mark)
                .size(px(crate::theme::ICON_SIZE))
                .text_color(mark_color),
        )
        .child(strong().flex_1().child(account.name()))
        .children(
            usage
                .and_then(|(usage, _)| usage.plan.clone())
                .map(|plan| div().text_color(theme.text_muted).child(plan)),
        );
    let windows = usage.into_iter().flat_map(|(usage, _)| {
        usage.windows.iter().enumerate().map(|(index, limit)| {
            let warning = warning(limit.remaining, theme).filter(|_| !account.stale());
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(spacing::XS))
                        .child(div().min_w_0().truncate().child(limit.name.clone()))
                        .child(
                            strong()
                                .flex_none()
                                .when_some(warning, |left, color| left.text_color(color))
                                .child(format!("{}% left", limit.remaining)),
                        ),
                )
                .child(
                    Progress::new(format!("plan-usage-window-{index}"))
                        .value(f32::from(limit.remaining))
                        .color(warning.unwrap_or(theme.text_muted))
                        .w_full()
                        .h(px(WINDOW_METER_HEIGHT)),
                )
                .children(
                    limit
                        .resets_at
                        .and_then(|at| reset_label(at, now))
                        .map(quiet),
                )
        })
    });
    div()
        .id("plan-usage-card")
        .debug_selector(|| "plan-usage-card".to_owned())
        .menu_surface_style(cx)
        .flex()
        .flex_col()
        .w(px(crate::theme::CONTEXT_USAGE_POPUP_WIDTH))
        .p(px(spacing::MD))
        .gap(px(spacing::SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text)
        .child(title)
        .children(windows)
        .when(usage.is_none(), |card| {
            if reading.is_some() {
                card.child(strong().child("Usage unavailable"))
            } else {
                card.child(div().text_color(theme.text_muted).child("Checking usage…"))
            }
        })
        .when_some(reading, |card, reading| {
            card.children(reading.problem.clone())
                .child(quiet(checked_label(reading, now)))
        })
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Render};
    use hull_runtime::{PlanUsage, UsageWindow};

    use super::*;

    struct Host(Vec<Account>);

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let morph = Morph {
                progress: 1.,
                rail: false,
            };
            div().size_full().flex().flex_col().justify_end().child(
                div()
                    .w(px(220.))
                    .children(rows(&self.0, morph, 220., window, cx)),
            )
        }
    }

    fn account(id: &str, left: Option<u8>, problem: Option<&str>) -> Account {
        let now = Timestamp::now();
        let route = RouteId::from(id);
        Account {
            route: route.clone(),
            provider: AuthProvider::Anthropic,
            ordinal: None,
            reading: (left.is_some() || problem.is_some()).then(|| SubscriptionUsage {
                route,
                provider: AuthProvider::Anthropic,
                checked: now,
                usage: left.map(|remaining| {
                    let window = UsageWindow {
                        name: "5-hour".to_owned(),
                        remaining,
                        resets_at: None,
                    };
                    let usage = PlanUsage {
                        plan: None,
                        windows: vec![window],
                    };
                    (usage, now)
                }),
                problem: problem.map(str::to_owned),
            }),
        }
    }

    #[gpui::test]
    fn a_changed_sign_in_drops_the_previous_accounts_figures(cx: &mut gpui::TestAppContext) {
        let (_root, _runtime, _executor, data) =
            crate::runtime_data::test_support::local_project_fixture();
        let sidebar = cx.new(|_| Sidebar::new(Vec::new()));
        sidebar.update(cx, |sidebar, cx| {
            sidebar.data = Some(data.host_data());
            sidebar.plan_usage = vec![account("route", Some(40), None)];
            sidebar.restart_usage(cx);
            assert!(sidebar.plan_usage.is_empty());
        });
    }

    #[gpui::test]
    fn keyboard_focus_opens_the_card_and_no_reading_is_never_zero(cx: &mut gpui::TestAppContext) {
        let accounts = vec![
            account("none-left", Some(0), None),
            account("unread", None, None),
            account(
                "failed",
                None,
                Some("The provider didn\u{2019}t report usage."),
            ),
        ];
        let shown: Vec<_> = accounts.iter().map(Account::summary).collect();
        assert_eq!(
            shown,
            [
                "Claude · 0% left",
                "Claude · checking…",
                "Claude · unavailable"
            ]
        );

        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|_, _| Host(accounts));
        window.update(|window, cx| {
            window.activate_window();
            window.draw(cx).clear(cx);
        });
        window.run_until_parked();
        let row = window.debug_bounds("plan-usage-none-left").unwrap();
        assert!(window.debug_bounds("plan-usage-card").is_none());

        window.simulate_keystrokes("shift");
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        let card = window.debug_bounds("plan-usage-card").unwrap();
        assert!(card.left() >= row.right(), "the card opens beside the row");
        assert_eq!(window.debug_bounds("plan-usage-none-left"), Some(row));

        window.simulate_keystrokes("escape");
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("plan-usage-card").is_none());
    }
}
