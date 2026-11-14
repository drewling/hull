use super::SettingsView;
use crate::{
    components::settings_section,
    runtime_data::RuntimeHostData,
    theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, Theme, spacing},
    voice_preferences::VoicePreferences,
};
use gpui::{
    Context, InteractiveElement, IntoElement, StatefulInteractiveElement, div, prelude::*, px,
};
use gpui_component::{Disableable, switch::Switch};
use gpui_kit::TestSupportExt;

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
    let preferences = cx.try_global::<VoicePreferences>();
    let enabled = file_access
        .data
        .as_ref()
        .map(RuntimeHostData::file_tools_limited_to_project)
        .or_else(|| preferences.map(|preferences| preferences.limit_file_tools_to_project))
        .unwrap_or(false);
    let needs_recovery = file_access
        .data
        .as_ref()
        .is_some_and(RuntimeHostData::file_tool_limit_needs_recovery);
    let ready = file_access.data.is_some() && !file_access.runtime_starting;
    let description = if ready {
        "When on, file tools stay inside the selected project's folder. Hull chat must name a project. Shell, MCP, hooks, @file, commands and skills are unaffected."
    } else if file_access.runtime_starting {
        "Hull is starting. This setting is temporarily unavailable."
    } else {
        "Start Hull to change this setting."
    };
    let row = render_limit_row(file_access, enabled, description, theme, cx);
    let content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(row)
        .when_some(
            recovery_message(file_access.error, needs_recovery, theme),
            |section, message| section.child(message),
        );
    settings_section(
        "File access",
        "Choose where file tools may read and write.",
        None,
        content,
        cx,
    )
}

fn recovery_message(error: bool, needs_recovery: bool, theme: Theme) -> Option<gpui::AnyElement> {
    let message = match (error, needs_recovery) {
        (true, true) => {
            "Could not save this setting. File tools remain limited; repair preferences.json."
        }
        (true, false) => "Could not save this setting. The previous value remains.",
        (false, true) => {
            "Saved file access preference could not be read. Repair preferences.json; file tools remain limited."
        }
        (false, false) => return None,
    };
    Some(
        div()
            .id("file-access-recovery-warning")
            .role(gpui::Role::Alert)
            .aria_label(message)
            .test_support()
            .w_full()
            .text_size(px(META_SIZE))
            .text_color(theme.status_error)
            .child(message.to_owned())
            .into_any_element(),
    )
}

fn render_limit_row(
    file_access: &FileAccess,
    enabled: bool,
    description: &str,
    theme: Theme,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let ready = file_access.data.is_some() && !file_access.runtime_starting;
    let weak = cx.entity().downgrade();
    let switch_weak = weak.clone();
    let details = render_details(description, theme);
    let row = div()
        .id("limit-file-tools-setting")
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .child(details)
        .child(
            div()
                .id("limit-file-tools-switch-wrapper")
                .flex_shrink_0()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    Switch::new("limit-file-tools-switch")
                        .checked(enabled)
                        .accessibility_label("Limit file tools to project folders")
                        .tab_stop(true)
                        .disabled(!ready)
                        .on_change(move |checked, _, cx| {
                            switch_weak
                                .update(cx, |view, cx| {
                                    view.file_access.set_enabled(*checked, cx);
                                })
                                .ok();
                        }),
                ),
        );
    if ready {
        theme.list_row(row, false).on_click(move |_, _, cx| {
            weak.update(cx, |view, cx| view.file_access.set_enabled(!enabled, cx))
                .ok();
        })
    } else {
        row.w_full().rounded_none()
    }
}

fn render_details(description: &str, theme: Theme) -> impl IntoElement {
    div()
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
        )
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
            let target = if next {
                gpui::point(switch.origin.x - gpui::px(spacing::XXXL), switch.center().y)
            } else {
                switch.center()
            };
            window.simulate_click(target, gpui::Modifiers::default());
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

    fn start_host_with_preferences(
        root: &std::path::Path,
        preferences: &[u8],
    ) -> crate::runtime_data::RuntimeHost {
        std::fs::write(root.join("preferences.json"), preferences).unwrap();
        crate::runtime_data::test_support::start_test_host(root.to_path_buf()).unwrap()
    }

    #[gpui::test]
    async fn recovery_warning_uses_runtime_status_when_app_snapshot_is_off(
        test_cx: &mut gpui::TestAppContext,
    ) {
        const WARNING: &str = "Saved file access preference could not be read. Repair preferences.json; file tools remain limited.";
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        std::fs::write(&path, br#"{"limit_file_tools_to_project":false}"#).unwrap();
        let app_preferences = VoicePreferences::load(Some(root.path()));
        let mut host = start_host_with_preferences(root.path(), b"not json");
        let host_data = host.data();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(KeymapState::default());
            cx.set_global(app_preferences);
        });
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.file_access.set_runtime_state(Some(host_data), false);
            view
        });
        window.update(|_, cx| {
            settings.update(cx, |view, _| view.scroll.scroll_to_bottom());
        });
        let items = wait_for_rendered_view(window, Duration::from_secs(5), |items| {
            items.iter().any(|item| {
                item.label() == Some("Limit file tools to project folders")
                    && item.checked() == Some(true)
                    && item.visible()
            }) && items
                .iter()
                .any(|item| item.label() == Some(WARNING) && item.visible())
        })
        .await;
        assert!(items.iter().any(|item| {
            item.label() == Some("Limit file tools to project folders")
                && item.checked() == Some(true)
                && item.visible()
        }));
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some(WARNING) && item.visible())
        );
        assert!(!test_cx.update(|cx| cx.global::<VoicePreferences>().limit_file_tools_to_project));
        drop(settings);
        crate::runtime_data::test_support::shutdown_test_host(&mut host);
    }

    #[gpui::test]
    async fn recovery_warning_stays_hidden_when_runtime_status_is_valid(
        test_cx: &mut gpui::TestAppContext,
    ) {
        const WARNING: &str = "Saved file access preference could not be read. Repair preferences.json; file tools remain limited.";
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("preferences.json");
        std::fs::write(&path, b"not json").unwrap();
        let app_preferences = VoicePreferences::load(Some(root.path()));
        let mut host =
            start_host_with_preferences(root.path(), br#"{"limit_file_tools_to_project":false}"#);
        let host_data = host.data();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(KeymapState::default());
            cx.set_global(app_preferences);
        });
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.file_access.set_runtime_state(Some(host_data), false);
            view
        });
        window.update(|_, cx| {
            settings.update(cx, |view, _| view.scroll.scroll_to_bottom());
        });
        let items = wait_for_rendered_view(window, Duration::from_secs(5), |items| {
            items.iter().any(|item| {
                item.label() == Some("Limit file tools to project folders")
                    && item.checked() == Some(false)
                    && item.visible()
            })
        })
        .await;
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some(WARNING) && item.visible())
        );
        assert!(test_cx.update(|cx| cx.global::<VoicePreferences>().limit_file_tools_to_project));
        drop(settings);
        crate::runtime_data::test_support::shutdown_test_host(&mut host);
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
