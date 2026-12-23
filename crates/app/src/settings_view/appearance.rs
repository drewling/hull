use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WindowAppearance, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use super::{SettingsEvent, SettingsPage, SettingsView};
use crate::app_icon::{self, AppIcon};
use crate::components::settings_section;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};

const SETTINGS_APPEARANCE_MENU_WIDTH: f32 = 160.0;
const SETTINGS_APPEARANCE_WIDTH: f32 = 320.0;
const APP_ICON_CHOICE_WIDTH: f32 = 72.0;

struct AppearanceSaveToast;
struct AppIconToast;

impl SettingsView {
    fn save_appearance(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        window.remove_toast::<AppearanceSaveToast>(cx);
        self.appearance_failure = None;
        let appearance = self.appearance;
        if cx
            .global_mut::<crate::voice_preferences::VoicePreferences>()
            .set_appearance(appearance)
            .is_ok()
        {
            return;
        }
        let failure = std::rc::Rc::new(std::cell::Cell::new(false));
        self.appearance_failure = Some(failure.clone());
        let weak = cx.weak_entity();
        let dismiss_view = weak.clone();
        let dismiss_failure = failure.clone();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id::<AppearanceSaveToast>()
                .message("Couldn’t save appearance.")
                .with_dismiss("dismiss-appearance-save")
                .on_dismiss(move |_, cx| {
                    drop(dismiss_view.update(cx, |view, cx| {
                        if view.appearance == appearance
                            && view
                                .appearance_failure
                                .as_ref()
                                .is_some_and(|live| std::rc::Rc::ptr_eq(live, &dismiss_failure))
                        {
                            dismiss_failure.set(true);
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let failure = failure.clone();
                    crate::components::toast_retry("appearance-save-retry").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                if view.appearance == appearance
                                    && view.appearance_failure.as_ref().is_some_and(|live| {
                                        std::rc::Rc::ptr_eq(live, &failure) && !live.get()
                                    })
                                {
                                    view.save_appearance(window, cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    /// Applies and saves the appearance, offering Retry when saving fails. Settings and the
    /// command palette both choose through here.
    pub(crate) fn choose_appearance(
        &mut self,
        appearance: Option<WindowAppearance>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.appearance = appearance;
        cx.emit(SettingsEvent::AppearanceChanged(appearance));
        self.save_appearance(window, cx);
        cx.notify();
    }

    /// Shows `icon` in the Dock at once and saves it for the next launch.
    fn choose_app_icon(
        &mut self,
        icon: AppIcon,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use crate::toast_stack::ToastWindowExt as _;
        window.remove_toast::<AppIconToast>(cx);
        let failure = if !app_icon::apply(icon) {
            Some("This build has no artwork for that icon.")
        } else if cx
            .global_mut::<crate::voice_preferences::VoicePreferences>()
            .set_app_icon(icon)
            .is_err()
        {
            Some("Couldn’t save the app icon.")
        } else {
            None
        };
        if let Some(message) = failure {
            window.push_toast(
                crate::toast_stack::Notice::error()
                    .id::<AppIconToast>()
                    .message(message),
                cx,
            );
        }
        cx.notify();
    }

    fn app_icon_choices(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .map(|preferences| preferences.app_icon)
            .unwrap_or_default();
        let theme = cx.hull_theme();
        let choices = AppIcon::ALL.into_iter().enumerate().map(|(index, icon)| {
            div()
                .id(("app-icon", index))
                .debug_selector(move || format!("app-icon-{}", icon.name()))
                .role(gpui::Role::RadioButton)
                .aria_toggled(gpui::Toggled::from(icon == selected))
                .aria_label(icon.label())
                .w(px(APP_ICON_CHOICE_WIDTH))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(spacing::XS))
                .py(px(spacing::SM))
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(if icon == selected {
                    theme.accent
                } else {
                    gpui::transparent_black().into()
                })
                .when(icon == selected, |choice| choice.bg(theme.selected))
                .hover(move |style| style.bg(theme.hover))
                .active(move |style| style.bg(theme.selected))
                .child(match app_icon::preview(icon) {
                    Some(image) => img(image)
                        .size(px(app_icon::PREVIEW_SIZE))
                        .into_any_element(),
                    None => div().size(px(app_icon::PREVIEW_SIZE)).into_any_element(),
                })
                .child(div().text_size(px(META_SIZE)).child(icon.label()))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.choose_app_icon(icon, window, cx);
                }))
        });
        let choices = div()
            .id("settings-app-icon")
            .role(gpui::Role::RadioGroup)
            .aria_label("App icon")
            .flex()
            .flex_wrap()
            .gap(px(spacing::XS))
            .children(choices.collect::<Vec<_>>())
            .on_key_down(
                cx.listener(move |view, event: &gpui::KeyDownEvent, window, cx| {
                    let forward = match event.keystroke.key.as_str() {
                        "right" | "down" => true,
                        "left" | "up" => false,
                        _ => return,
                    };
                    let current = AppIcon::ALL.iter().position(|icon| *icon == selected);
                    if let Some(next) =
                        crate::list_nav::step_wrapping(current, AppIcon::ALL.len(), forward)
                        && let Some(icon) = AppIcon::ALL.get(next)
                    {
                        view.choose_app_icon(*icon, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            );
        crate::theme::focus_ring_on(choices, &self.app_icon_focus, window, cx)
    }

    fn appearance_select(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.appearance;
        let label = match selected {
            None => "System",
            Some(WindowAppearance::Light | WindowAppearance::VibrantLight) => "Light",
            Some(WindowAppearance::Dark | WindowAppearance::VibrantDark) => "Dark",
        };
        let weak = cx.weak_entity();
        crate::components::select_trigger("settings-appearance-select", false, cx)
            .label(label)
            .w(px(SETTINGS_APPEARANCE_WIDTH))
            .dropdown_menu(move |menu, _, _| {
                [
                    ("System", None),
                    ("Light", Some(WindowAppearance::Light)),
                    ("Dark", Some(WindowAppearance::Dark)),
                ]
                .into_iter()
                .fold(
                    menu.max_w(px(SETTINGS_APPEARANCE_MENU_WIDTH)),
                    |menu, (label, appearance)| {
                        let weak = weak.clone();
                        menu.item(
                            PopupMenuItem::new(label)
                                .checked(selected == appearance)
                                .on_click(move |_, window, cx| {
                                    weak.update(cx, |view, cx| {
                                        if view.page == SettingsPage::Appearance {
                                            view.choose_appearance(appearance, window, cx);
                                        }
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
            })
    }

    pub(super) fn render_appearance(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let select = self.appearance_select(cx);
        let app_icons = self.app_icon_choices(window, cx);
        let weak = cx.weak_entity();
        let contrast = crate::components::toggle(
            "settings-increase-contrast",
            cx.hull_theme().increase_contrast,
            false,
            cx,
        )
        .accessibility_label("Increase contrast")
        .on_change(move |checked, _, _, cx| {
            weak.update(cx, |_, cx| {
                cx.emit(SettingsEvent::ContrastChanged(checked));
                cx.notify();
            })
            .ok();
        });
        let keep_awake = crate::components::toggle(
            "settings-keep-awake",
            cx.try_global::<crate::voice_preferences::VoicePreferences>()
                .is_some_and(|preferences| preferences.keep_awake),
            false,
            cx,
        )
        .accessibility_label("Keep Mac awake while seats work")
        .on_change({
            let weak = cx.weak_entity();
            move |checked, _, _, cx| {
                weak.update(cx, |view, cx| {
                    view.notice = cx
                        .global_mut::<crate::voice_preferences::VoicePreferences>()
                        .set_keep_awake(checked)
                        .err()
                        .map(|error| (None, format!("Could not save Keep Mac awake: {error}")));
                    cx.notify();
                })
                .ok();
            }
        });
        let muted = cx.hull_theme().text_muted;
        let content = div()
            .flex()
            .flex_col()
            .gap(px(spacing::XL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .child(div().text_size(px(BODY_SIZE)).child("Appearance"))
                    .child(select)
                    .when_some(
                        self.appearance_failure
                            .as_ref()
                            .filter(|failure| failure.get())
                            .cloned(),
                        |content, failure| {
                            let weak = cx.weak_entity();
                            let appearance = self.appearance;
                            content.child(
                                crate::components::action_button(
                                    "retry-saving-appearance",
                                    crate::components::ActionVariant::Default,
                                    crate::components::ActionSize::Small,
                                )
                                .label("Retry saving appearance")
                                .w(px(SETTINGS_APPEARANCE_WIDTH))
                                .on_click(move |_, window, cx| {
                                    drop(weak.update(cx, |view, cx| {
                                        if view.page == SettingsPage::Appearance
                                            && view.appearance == appearance
                                            && view.appearance_failure.as_ref().is_some_and(
                                                |live| {
                                                    std::rc::Rc::ptr_eq(live, &failure)
                                                        && live.get()
                                                },
                                            )
                                        {
                                            view.save_appearance(window, cx);
                                            cx.notify();
                                        }
                                    }));
                                }),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .child(div().text_size(px(BODY_SIZE)).child("App icon"))
                    .child(app_icons),
            )
            .child(
                div()
                    .w(px(SETTINGS_APPEARANCE_WIDTH))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(BODY_SIZE)).child("Increase contrast"))
                    .child(contrast),
            )
            .child(
                div()
                    .w(px(SETTINGS_APPEARANCE_WIDTH))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(BODY_SIZE))
                                    .child("Keep Mac awake while seats work"),
                            )
                            .child(keep_awake),
                    )
                    .child(div().text_size(px(META_SIZE)).text_color(muted).child(
                        "Prevents idle sleep while a seat is working and the Mac is plugged in. \
                         The display can still sleep.",
                    )),
            );
        settings_section("Appearance", "Choose how Hull looks.", None, content, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn choosing_appearance_applies_it_and_offers_retry_when_saving_fails(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::theme::init_test_app);
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("not-a-folder");
        std::fs::write(&blocked, b"").unwrap();
        cx.update(|cx| {
            cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
                &blocked,
            )));
        });
        let (settings, window) = cx.add_window_view(SettingsView::new);
        let emitted = std::rc::Rc::new(std::cell::Cell::new(None));
        let seen = emitted.clone();
        window.update(|window, cx| {
            cx.subscribe(&settings, move |_, event, _| {
                if let SettingsEvent::AppearanceChanged(appearance) = event {
                    seen.set(Some(*appearance));
                }
            })
            .detach();
            settings.update(cx, |view, cx| {
                view.choose_appearance(Some(WindowAppearance::Dark), window, cx);
            });
            assert!(settings.read(cx).appearance_failure.is_some());
        });
        assert_eq!(emitted.get(), Some(Some(WindowAppearance::Dark)));
    }

    #[gpui::test]
    fn arrow_keys_choose_the_app_icon_and_wrap(cx: &mut gpui::TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
                dir.path(),
            )));
        });
        let (settings, window) = cx.add_window_view(SettingsView::new);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.page = SettingsPage::Appearance;
                view.app_icon_focus.focus(window, cx);
                cx.notify();
            });
        });
        window.run_until_parked();
        for (key, expected) in [("left", AppIcon::Ember), ("right", AppIcon::Classic)] {
            window.simulate_keystrokes(key);
            window.update(|_, cx| {
                let preferences = cx.global::<crate::voice_preferences::VoicePreferences>();
                assert_eq!(preferences.app_icon, expected);
            });
        }
    }
}
