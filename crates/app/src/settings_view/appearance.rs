use gpui::{
    Context, IntoElement, ParentElement as _, Styled as _, WindowAppearance, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use super::{SettingsEvent, SettingsPage, SettingsView};
use crate::components::settings_section;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, spacing};

const SETTINGS_APPEARANCE_MENU_WIDTH: f32 = 160.0;
const SETTINGS_APPEARANCE_WIDTH: f32 = 320.0;

struct AppearanceSaveToast;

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
                    crate::theme::toast_retry("appearance-save-retry").on_click(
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
                                            view.appearance = appearance;
                                            cx.emit(SettingsEvent::AppearanceChanged(appearance));
                                            view.save_appearance(window, cx);
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
            })
    }

    pub(super) fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let select = self.appearance_select(cx);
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
                    .w(px(SETTINGS_APPEARANCE_WIDTH))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(BODY_SIZE)).child("Increase contrast"))
                    .child(contrast),
            );
        settings_section("Appearance", "Choose how Hull looks.", None, content, cx)
    }
}
