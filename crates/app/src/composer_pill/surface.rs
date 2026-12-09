use super::*;
use crate::theme::{
    BODY_SIZE, COMPOSER_RADIUS, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS,
    INLINE_ICON_SIZE, META_SIZE, spacing,
};
use gpui::AnyElement;
use gpui_component::{
    Disableable, FocusableExt as _, Icon, IconName, Sizable,
    input::{InputToken, Textarea},
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt;

const COMPOSER_SHADOW_OFFSET: f32 = 2.0;
const COMPOSER_SHADOW_BLUR: f32 = 8.0;
const COMPOSER_SHADOW_OPACITY: f32 = 0.06;
// Below this window width, the sidebar rail and composer insets leave too little
// room for two first-run cards with their full titles and descriptions.
const FIRST_RUN_SINGLE_COLUMN_WIDTH: f32 = 560.0;
/// Each attached file's chip in a composer draft; chips wrap onto more rows.
const COMPOSER_ATTACHMENT_CHIP_WIDTH: f32 = 184.0;
const COMPOSER_ATTACHMENT_NAME_WIDTH: f32 = 116.0;
const COMPOSER_RECOVERY_LINE_HEIGHT: f32 = 15.0;
const SKILL_TOKEN_RADIUS: f32 = 4.0;
const SKILL_TOKEN_HORIZONTAL_PADDING: f32 = 6.0;

impl Composer {
    pub(super) fn open_folder_element(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.status.show_open_folder {
            return None;
        }
        let theme = cx.hull_theme();
        let folder = crate::components::welcome_card(
            gpui_kit::base::Button::new("hull-open-folder")
                .accessibility_label("Open folder")
                .disabled(self.status.host_unavailable)
                .track_focus(&self.focus.open_folder)
                .tab_stop(true)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::OpenFolder))),
            theme,
            self.focus.open_folder.is_focused(window) && window.last_input_was_keyboard(),
        )
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(spacing::COMPACT))
                .child(
                    Icon::new(IconName::Folder)
                        .with_size(px(crate::theme::ICON_SIZE))
                        .text_color(theme.text_muted),
                )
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
            .filter(|notice| notice.inline && notice.welcome)
            .and_then(|notice| self.recovery_action(notice, window, cx));
        Some(
            div()
                .w_full()
                .mt(px(spacing::MD))
                .flex()
                .flex_col()
                .gap(px(spacing::COMPACT))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .line_height(px(15.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child("Get started"),
                )
                .child(
                    div()
                        .w_full()
                        .grid()
                        .grid_cols(
                            if window.viewport_size().width < px(FIRST_RUN_SINGLE_COLUMN_WIDTH) {
                                1
                            } else {
                                2
                            },
                        )
                        .gap(px(spacing::SM))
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
        if self.status.attachments.is_empty() {
            return None;
        }
        let chips = self
            .status
            .attachments
            .iter()
            .zip(&self.focus.remove_attachments)
            .enumerate()
            .map(|(index, (attachment, focus))| {
                self.attachment_chip(index, attachment.clone(), focus, window, cx)
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(px(spacing::XS))
                .children(chips)
                .into_any_element(),
        )
    }

    fn attachment_chip(
        &self,
        index: usize,
        attachment: std::sync::Arc<crate::runtime_data::PendingAttachment>,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let name = attachment.display_name.clone();
        let id = format!("{}.attachment-remove-{index}", self.config.id_prefix);
        let click_handler = Self::emit(cx, ComposerEvent::RemoveAttachment(attachment));
        let disabled = self.status.attachment_busy || self.status.sending;
        let button = crate::components::action_button(
            id.clone(),
            crate::components::ActionVariant::Icon,
            crate::components::ActionSize::Default,
        )
        .accessibility_id(id.clone())
        .accessibility_label(format!("Remove {name}"))
        .tooltip("Remove file")
        .icon(IconName::Close)
        .disabled(disabled)
        .track_focus(focus)
        .tab_stop(!disabled)
        .focus_ring(false)
        .when(!disabled, |button| {
            button.on_click(move |event, window, cx| click_handler(event, window, cx))
        });
        let remove_control = crate::theme::round_focus_frame(
            button,
            focus,
            window,
            cx,
            (CONTROL_HEIGHT, CONTROL_HEIGHT_SM),
        );
        let remove_selector = id.clone();
        let remove = div()
            .ml_auto()
            .debug_selector(move || remove_selector.clone())
            .child(remove_control)
            .into_any_element();
        let tooltip_name = name.clone();
        let label = div()
            .id(format!("{}.attachment-name-{index}", self.config.id_prefix))
            .min_w_0()
            .max_w(px(COMPOSER_ATTACHMENT_NAME_WIDTH))
            .flex_1()
            .truncate()
            .text_size(px(crate::theme::BODY_SIZE))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .tooltip(move |window, cx| Tooltip::new(tooltip_name.clone()).build(window, cx))
            .child(name.clone())
            .test_support();
        let chip = crate::components::outlined_surface(
            div().id(format!("{}.attachment-chip-{index}", self.config.id_prefix)),
            theme,
        )
        .relative()
        .w(px(COMPOSER_ATTACHMENT_CHIP_WIDTH))
        .h(px(CONTROL_HEIGHT))
        .flex()
        .items_center()
        .gap(px(spacing::ICON_GAP))
        .pl(px(spacing::XS))
        .pr(px(spacing::XXS))
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.surface)
        .aria_label(format!("Attached file: {name}"))
        .child(
            Icon::new(IconName::FileText)
                .with_size(px(INLINE_ICON_SIZE))
                .text_color(theme.text_muted),
        )
        .child(label)
        .child(remove);
        chip.test_support().into_any_element()
    }

    pub(super) fn surface(
        &self,
        editor_height: gpui::Pixels,
        motion: ((f32, f32), f32),
        voice_busy: bool,
        attachment_tray: Option<AnyElement>,
        on_paste: impl Fn(&gpui::ClipboardItem, &mut Window, &mut App) -> bool + 'static,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        // The first row of chips comes out of the editor's fixed height instead of adding to it;
        // only chips that wrap onto more rows make the composer taller.
        let text_height = if attachment_tray.is_some() {
            editor_height - px(CONTROL_HEIGHT + spacing::XXS)
        } else {
            editor_height
        };
        div()
            .id(format!("{}.surface", self.config.id_prefix))
            .debug_selector(|| "composer-surface".into())
            .relative()
            .w_full()
            .max_w(px(self.config.max_width))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(gpui::transparent_black())
            .shadow(vec![
                gpui::BoxShadow::new(
                    px(0.),
                    px(COMPOSER_SHADOW_OFFSET),
                    gpui::hsla(0., 0., 0., COMPOSER_SHADOW_OPACITY),
                )
                .blur_radius(px(COMPOSER_SHADOW_BLUR)),
            ])
            .text_color(theme.text)
            .children(outline::outline_layers(
                self.status.glow,
                motion,
                theme,
                format!("{}.surface-glass", self.config.id_prefix),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .min_h(editor_height)
                    .child(
                        Textarea::new(&self.editor)
                            .on_paste(on_paste)
                            .token(|token, _, cx| {
                                let theme = cx.hull_theme();
                                InputToken::new(token)
                                    .rounded(px(SKILL_TOKEN_RADIUS))
                                    .px(px(SKILL_TOKEN_HORIZONTAL_PADDING))
                                    .text_size(px(BODY_SIZE))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .when(!token.is_selected(), |chip| {
                                        chip.bg(theme.surface)
                                            .border_color(theme.border)
                                            .text_color(theme.accent)
                                    })
                            })
                            .xsmall()
                            .ml(px(-spacing::XXS))
                            .appearance(false)
                            .bordered(false)
                            .disabled(self.status.editor_disabled || voice_busy)
                            .bg(gpui::transparent_black())
                            .h(text_height)
                            .w_full()
                            .text_size(px(crate::theme::LARGE_BODY_SIZE))
                            .text_color(theme.text)
                            .accessibility_id(format!("{}.input", self.config.id_prefix))
                            .aria_label(self.status.input_label.clone()),
                    )
                    // The design puts the files under the draft text.
                    .children(attachment_tray),
            )
            .children(
                self.status
                    .recovery_notice
                    .as_ref()
                    .filter(|notice| {
                        notice.inline && !(notice.welcome && self.status.show_open_folder)
                    })
                    .map(|notice| {
                        div()
                            .id(format!("{}.recovery-status", self.config.id_prefix))
                            .role(gpui::Role::Status)
                            .aria_label(notice.message.clone())
                            .text_size(px(crate::theme::META_SIZE))
                            .line_height(px(COMPOSER_RECOVERY_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(notice.message.clone())
                            .test_support()
                    }),
            )
    }

    pub(super) fn container(
        &self,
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
            .child(pill)
            .when_some(open_folder, gpui::ParentElement::child)
    }
}
