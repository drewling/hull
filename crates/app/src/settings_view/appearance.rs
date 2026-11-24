use gpui::{Context, IntoElement, ParentElement as _, Styled as _, WindowAppearance, div, px};
use gpui_component::{
    Sizable as _,
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
};

use super::{SettingsEvent, SettingsView};
use crate::components::settings_section;
use crate::theme::{BODY_SIZE, spacing};

impl SettingsView {
    pub(super) fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.appearance;
        let label = match selected {
            None => "System",
            Some(WindowAppearance::Light | WindowAppearance::VibrantLight) => "Light",
            Some(WindowAppearance::Dark | WindowAppearance::VibrantDark) => "Dark",
        };
        let weak = cx.weak_entity();
        let select = Button::new("settings-appearance-select")
            .label(label)
            .dropdown_caret(true)
            .small()
            .outline()
            .w(px(crate::theme::SETTINGS_APPEARANCE_WIDTH))
            .dropdown_menu(move |menu, _, _| {
                [
                    ("System", None),
                    ("Light", Some(WindowAppearance::Light)),
                    ("Dark", Some(WindowAppearance::Dark)),
                ]
                .into_iter()
                .fold(menu, |menu, (label, appearance)| {
                    let weak = weak.clone();
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(selected == appearance)
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |view, cx| {
                                    view.appearance = appearance;
                                    cx.emit(SettingsEvent::AppearanceChanged(appearance));
                                    cx.notify();
                                })
                                .ok();
                            }),
                    )
                })
            });
        let weak = cx.weak_entity();
        let contrast = Switch::new("settings-increase-contrast")
            .accessibility_label("Increase contrast")
            .checked(self.increase_contrast)
            .tab_stop(true)
            .on_change(move |checked, _, cx| {
                weak.update(cx, |view, cx| {
                    view.increase_contrast = *checked;
                    cx.emit(SettingsEvent::ContrastChanged(*checked));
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
                    .child(select),
            )
            .child(
                div()
                    .w(px(crate::theme::SETTINGS_APPEARANCE_WIDTH))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(BODY_SIZE)).child("Increase contrast"))
                    .child(contrast),
            );
        settings_section("Appearance", "Choose how Hull looks.", None, content, cx)
    }
}
