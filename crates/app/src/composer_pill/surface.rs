use super::*;
use gpui::AnyElement;
use gpui_component::input::Textarea;

impl Composer {
    pub(super) fn surface(
        &self,
        editor_height: gpui::Pixels,
        voice_busy: bool,
        border: gpui::Rgba,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        div()
            .id(format!("{}.surface", self.config.id_prefix))
            .w_full()
            .max_w(px(self.config.max_width))
            .flex()
            .flex_col()
            .gap(px(if self.config.reserve_model_status_line {
                spacing::SM
            } else {
                spacing::XS
            }))
            .p(px(spacing::SM))
            .rounded(px(crate::theme::SURFACE_RADIUS))
            .border_1()
            .border_color(border)
            .bg(theme.raised)
            .shadow_lg()
            .text_color(theme.text)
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
    }

    pub(super) fn container(
        &self,
        recovery_notice: Option<AnyElement>,
        pill: impl IntoElement,
        examples: Vec<AnyElement>,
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
            .child(pill)
            .when(!examples.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(spacing::XS))
                        .children(examples),
                )
            })
    }
}
