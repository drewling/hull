use super::SettingsView;
use crate::{
    components::settings_section,
    runtime_data::RuntimeHostData,
    theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, Theme, spacing},
    voice_preferences::VoicePreferences,
};
use gpui::{Context, IntoElement, div, prelude::*, px};
use gpui_component::{Disableable, switch::Switch};

#[derive(Default)]
pub(super) struct FileAccess {
    data: Option<RuntimeHostData>,
    runtime_starting: bool,
    error: bool,
}

impl FileAccess {
    pub(super) fn set_runtime_state(
        &mut self,
        data: Option<RuntimeHostData>,
        runtime_starting: bool,
    ) {
        self.data = data;
        self.runtime_starting = runtime_starting;
        self.error = false;
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<SettingsView>) {
        self.error = false;
        let Some(data) = self.data.as_ref() else {
            return;
        };
        let data = data.clone();
        let result = cx
            .global_mut::<VoicePreferences>()
            .set_limit_file_tools_to_project(enabled);
        if result.is_ok() {
            data.set_file_tools_limited_to_project(enabled);
        } else {
            self.error = true;
        }
        cx.notify();
    }
}

pub(super) fn render(file_access: &FileAccess, cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
    let enabled = file_access
        .data
        .as_ref()
        .map(RuntimeHostData::file_tools_limited_to_project)
        .or_else(|| {
            cx.try_global::<VoicePreferences>()
                .map(|preferences| preferences.limit_file_tools_to_project)
        })
        .unwrap_or(false);
    let ready = file_access.data.is_some() && !file_access.runtime_starting;
    let description = if ready {
        "When on, file tools stay inside the selected project's folder. Hull chat must name a project. Shell, MCP, hooks, @file, commands and skills are unaffected."
    } else if file_access.runtime_starting {
        "Hull is starting. This setting is temporarily unavailable."
    } else {
        "Start Hull to change this setting."
    };
    let weak = cx.entity().downgrade();
    let details = render_details(file_access, description, theme);
    let row = theme.list_row(
        div()
            .id("limit-file-tools-setting")
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .flex()
            .items_center()
            .gap(px(spacing::MD))
            .child(details)
            .child(
                Switch::new("limit-file-tools-switch")
                    .flex_shrink_0()
                    .checked(enabled)
                    .accessibility_label("Limit file tools to project folders")
                    .tab_stop(true)
                    .disabled(!ready)
                    .on_change(move |checked, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.file_access.set_enabled(*checked, cx);
                        })
                        .ok();
                    }),
            ),
        false,
    );
    settings_section(
        "File access",
        "Choose where file tools may read and write.",
        None,
        row,
        cx,
    )
}

fn render_details(file_access: &FileAccess, description: &str, theme: Theme) -> impl IntoElement {
    let details = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .child("Limit file tools to project folders"),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(description.to_owned()),
        );
    if file_access.error {
        details.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child("Could not save this setting. The previous value remains."),
        )
    } else {
        details
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{keymap::KeymapState, notification_test_support::wait_for_rendered_view};
    use std::time::Duration;

    #[gpui::test]
    async fn file_access_switch_persists_and_updates_the_running_runtime(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        let (root, _store, _runtime, _executor, data) =
            crate::runtime_data::test_support::decision_runtime_fixture();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(KeymapState::default());
            cx.set_global(VoicePreferences::load(Some(root.path())));
        });
        let host_data = data.host_data();
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.file_access.set_runtime_state(Some(host_data), false);
            view
        });
        let switch_items = |checked| {
            move |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
                items.iter().any(|item| {
                    item.label() == Some("Limit file tools to project folders")
                        && item.checked() == Some(checked)
                        && item.visible()
                })
            }
        };
        let mut checked = false;
        window.update(|_, cx| {
            settings.update(cx, |view, _| view.scroll.scroll_to_bottom());
        });
        for next in [true, false, true] {
            let items =
                wait_for_rendered_view(window, Duration::from_secs(5), switch_items(checked)).await;
            let switch = items
                .iter()
                .find(|item| {
                    item.label() == Some("Limit file tools to project folders")
                        && item.checked() == Some(checked)
                        && item.visible()
                })
                .unwrap()
                .bounds();
            window.simulate_click(switch.center(), gpui::Modifiers::default());
            wait_for_rendered_view(window, Duration::from_secs(5), switch_items(next)).await;
            checked = next;
        }
        assert!(data.host_data().file_tools_limited_to_project());
        let preferences =
            test_cx.update(|cx| cx.global::<VoicePreferences>().limit_file_tools_to_project);
        assert!(preferences);
        let saved: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.path().join("preferences.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["limit_file_tools_to_project"], true);
        drop(settings);
    }

    #[gpui::test]
    async fn file_access_switch_is_disabled_without_a_runtime(test_cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(KeymapState::default());
            cx.set_global(VoicePreferences::load(Some(root.path())));
        });
        let (_settings, window) = test_cx.add_window_view(SettingsView::new);
        let items = wait_for_rendered_view(window, Duration::from_secs(5), |items| {
            items.iter().any(|item| {
                item.label() == Some("Limit file tools to project folders")
                    && item.disabled() == Some(true)
            })
        })
        .await;
        assert!(items.iter().any(|item| {
            item.label() == Some("Limit file tools to project folders")
                && item.disabled() == Some(true)
        }));
    }
}
