use super::*;
use crate::theme::COMPOSER_RADIUS;
use gpui::AnyElement;
use gpui_component::input::Textarea;
use gpui_kit::TestSupportExt;

impl Composer {
    pub(super) fn open_folder_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.status.show_open_folder {
            return None;
        }
        let theme = cx.hull_theme();
        let button = gpui_kit::base::Button::new("hull-open-folder")
            .accessibility_label("Open folder")
            .track_focus(&self.focus.open_folder)
            .tab_stop(true)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::OpenFolder)))
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .hover(|style| style.bg(theme.hover))
            .active(|style| style.bg(theme.selected))
            .focus_visible(|style| style.border_2().border_color(theme.focus))
            .child("Open folder");
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(spacing::XS))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .id("hull-no-project-hint")
                        .aria_label("Add a project folder so Hull has somewhere to work.")
                        .child("Add a project folder so Hull has somewhere to work.")
                        .test_support(),
                )
                .child(button)
                .when_some(self.status.open_folder_error.clone(), |row, error| {
                    row.child(div().text_color(theme.status_error).child(error))
                })
                .into_any_element(),
        )
    }

    pub(super) fn surface(
        &self,
        editor_height: gpui::Pixels,
        glow: super::outline::GlowLevel,
        voice_busy: bool,
        status_messages: Vec<gpui::AnyElement>,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        div()
            .id(format!("{}.surface", self.config.id_prefix))
            .relative()
            .w_full()
            .max_w(px(self.config.max_width))
            .flex()
            .flex_col()
            .gap(px(if self.config.reserve_model_status_line {
                spacing::SM
            } else {
                spacing::XS
            }))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(gpui::transparent_black())
            .shadow_md()
            .text_color(theme.text)
            .children(super::outline::outline_layers(
                glow,
                theme.border,
                theme.raised,
            ))
            .when(!self.status.initial_history_pending, |surface| {
                surface.children(status_messages)
            })
            .child(
                Textarea::new(&self.editor)
                    .appearance(false)
                    .bordered(false)
                    .disabled(self.status.editor_disabled || voice_busy)
                    .bg(gpui::transparent_black())
                    .h(editor_height)
                    .w_full()
                    .text_size(px(self.config.input_size))
                    .text_color(theme.text)
                    .accessibility_id(format!("{}.input", self.config.id_prefix))
                    .aria_label(self.status.input_label.clone()),
            )
            .children(
                self.status
                    .recovery_notice
                    .as_ref()
                    .filter(|notice| notice.inline)
                    .map(|notice| {
                        div()
                            .id(format!("{}.recovery-status", self.config.id_prefix))
                            .role(gpui::Role::Status)
                            .aria_label(notice.message.clone())
                            .text_size(px(crate::theme::META_SIZE))
                            .text_color(theme.text_muted)
                            .child(notice.message.clone())
                            .test_support()
                    }),
            )
    }

    pub(super) fn container(
        &self,
        recovery_notice: Option<AnyElement>,
        open_folder: Option<AnyElement>,
        pill: impl IntoElement,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(format!("{}.composer", self.config.id_prefix))
            .w_full()
            .max_w(px(self.config.max_width))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .when_some(recovery_notice, gpui::ParentElement::child)
            .when_some(open_folder, gpui::ParentElement::child)
            .child(pill)
    }
}
