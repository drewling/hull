use super::*;
use crate::theme::{
    COMPOSER_ATTACHMENT_CHIP_WIDTH, COMPOSER_RADIUS, CONTROL_RADIUS, INLINE_ICON_SIZE, LABEL_SIZE,
    META_SIZE, SURFACE_RADIUS, spacing,
};
use gpui::AnyElement;
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    input::Textarea,
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt;

impl Composer {
    pub(super) fn open_folder_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.status.show_open_folder {
            return None;
        }
        let theme = cx.hull_theme();
        let folder = gpui_kit::base::Button::new("hull-open-folder")
            .accessibility_label("Open folder")
            .track_focus(&self.focus.open_folder)
            .tab_stop(true)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::OpenFolder)))
            .h(px(crate::theme::WELCOME_CARD_HEIGHT))
            .flex_1()
            .max_w(px(crate::theme::WELCOME_CARD_WIDTH))
            .justify_start()
            .px(px(crate::theme::WELCOME_CARD_PADDING))
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(crate::theme::WELCOME_LABEL_SIZE))
            .hover(|style| style.bg(theme.hover))
            .active(|style| style.bg(theme.selected))
            .focus_visible(|style| style.border_2().border_color(theme.focus))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(Icon::new(IconName::Folder).with_size(px(INLINE_ICON_SIZE)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(spacing::ICON_GAP))
                            .child(
                                div()
                                    .line_height(px(spacing::MD))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("Open a project folder"),
                            )
                            .child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .line_height(px(spacing::MD))
                                    .text_color(theme.text_muted)
                                    .child("Give your team a workspace."),
                            ),
                    ),
            );
        let connect = self
            .status
            .recovery_notice
            .as_ref()
            .filter(|notice| notice.inline)
            .and_then(|notice| self.recovery_action(notice, cx));
        Some(
            div()
                .w_full()
                .mt(px(spacing::MD))
                .flex()
                .flex_col()
                .gap(px(crate::theme::WELCOME_CARD_GAP))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Get started"),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(crate::theme::WELCOME_CARD_GAP))
                        .children(connect)
                        .child(folder),
                )
                .into_any_element(),
        )
    }

    pub(super) fn attachment_tray(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let name = self.status.attachment_name.clone()?;
        let theme = cx.hull_theme();
        let chip = self.attachment_chip(&name, window, cx);
        let disclosure = div()
            .id(format!("{}.attachment-disclosure", self.config.id_prefix))
            .text_size(px(LABEL_SIZE))
            .line_height(px(crate::theme::COMPOSER_DISCLOSURE_LINE_HEIGHT))
            .text_color(theme.text_muted)
            .child(self.status.attachment_disclosure.unwrap_or(
                "The full text is sent to your provider and saved in this chat when you send.",
            ))
            .test_support();
        Some(
            div()
                .id(format!("{}.attachment-tray", self.config.id_prefix))
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(chip)
                .child(disclosure)
                .into_any_element(),
        )
    }

    fn attachment_chip(&self, name: &str, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.hull_theme();
        let id = format!("{}.attachment-remove", self.config.id_prefix);
        let listener = Self::emit(cx, ComposerEvent::RemoveAttachment);
        let click_handler = listener.clone();
        let button = Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label("Remove attachment")
            .tooltip("Remove file")
            .icon(IconName::Close)
            .size(px(super::COMPOSER_ACTION_SIZE))
            .rounded_full()
            .ghost()
            .disabled(self.status.attachment_busy || self.status.sending)
            .tab_stop(false)
            .on_click(move |event, window, cx| click_handler(event, window, cx))
            .into_any_element();
        let remove_control =
            Self::focusable_control(button, &self.focus.remove_attachment, window, &listener, cx);
        let remove_selector = format!("{}.attachment-remove", self.config.id_prefix);
        let remove = div()
            .debug_selector(move || remove_selector.clone())
            .child(remove_control)
            .into_any_element();
        let tooltip_name = name.to_owned();
        let label = div()
            .id(format!("{}.attachment-name", self.config.id_prefix))
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .text_ellipsis()
            .text_size(px(META_SIZE))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .tooltip(move |window, cx| Tooltip::new(tooltip_name.clone()).build(window, cx))
            .child(name.to_owned())
            .test_support();
        div()
            .id(format!("{}.attachment-chip", self.config.id_prefix))
            .w(px(COMPOSER_ATTACHMENT_CHIP_WIDTH))
            .h(px(super::COMPOSER_ACTION_SIZE))
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .px(px(spacing::XS))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .aria_label(format!("Attached file: {name}"))
            .child(Icon::new(IconName::FileText).with_size(px(INLINE_ICON_SIZE)))
            .child(label)
            .child(remove)
            .into_any_element()
    }

    pub(super) fn attachment_error_element(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let message = self.status.attachment_error.clone()?;
        let theme = cx.hull_theme();
        let mut row = div()
            .id(format!("{}.attachment-error", self.config.id_prefix))
            .w_full()
            .flex()
            .items_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .id(format!(
                        "{}.attachment-error.message",
                        self.config.id_prefix
                    ))
                    .role(gpui::Role::Status)
                    .aria_label(message.clone())
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(message)
                    .test_support(),
            );
        if self.status.attachment_error_retry {
            let id = format!("{}.attachment-error.retry", self.config.id_prefix);
            let listener = Self::emit(cx, ComposerEvent::AttachFile);
            let click_handler = listener.clone();
            let button = Button::new(id.clone())
                .accessibility_id(id.clone())
                .accessibility_label("Retry")
                .label("Retry")
                .small()
                .primary()
                .tab_stop(false)
                .on_click(move |event, window, cx| click_handler(event, window, cx))
                .into_any_element();
            let retry = Self::focusable_control(
                button,
                &self.focus.attachment_retry,
                window,
                &listener,
                cx,
            );
            row = row.child(div().debug_selector(move || id.clone()).child(retry));
        }
        Some(row.into_any_element())
    }

    pub(super) fn surface(
        &self,
        editor_height: gpui::Pixels,
        glow: super::outline::GlowLevel,
        voice_busy: bool,
        status_messages: Vec<gpui::AnyElement>,
        attachment_tray: Option<AnyElement>,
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
                    .when(self.status.attachment_name.is_some(), |input| {
                        input.xsmall()
                    })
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
            .children(attachment_tray)
            .children(
                self.status
                    .recovery_notice
                    .as_ref()
                    .filter(|notice| notice.inline && !self.status.show_open_folder)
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
            .child(pill)
            .when_some(open_folder, gpui::ParentElement::child)
    }
}
