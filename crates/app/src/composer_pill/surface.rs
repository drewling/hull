use super::*;
use crate::theme::{
    BODY_SIZE, COMPOSER_RADIUS, CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS,
    INLINE_ICON_SIZE, LABEL_SIZE, META_SIZE, spacing,
};
use gpui::AnyElement;
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    input::{InputToken, Textarea},
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt;

const COMPOSER_SHADOW_OFFSET: f32 = 2.0;
const COMPOSER_SHADOW_BLUR: f32 = 8.0;
const COMPOSER_SHADOW_OPACITY: f32 = 0.06;
/// The single-file chip shown in a composer draft.
const COMPOSER_ATTACHMENT_CHIP_WIDTH: f32 = 184.0;
const COMPOSER_ATTACHMENT_NAME_WIDTH: f32 = 116.0;
const COMPOSER_RECOVERY_LINE_HEIGHT: f32 = 15.0;
const SKILL_TOKEN_HEIGHT: f32 = 18.0;
const SKILL_TOKEN_RADIUS: f32 = 4.0;
const SKILL_TOKEN_HORIZONTAL_PADDING: f32 = 7.0;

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
        .on_prepaint(gpui_kit::base::Root::observe_actionable_bounds)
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
                        .grid_cols(2)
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
        let name = self.status.attachment_name.clone()?;
        let attachment = self.status.attachment_identity.clone()?;
        let theme = cx.hull_theme();
        let chip = self.attachment_chip(&name, attachment, window, cx);
        let disclosure = div()
            .id(format!("{}.attachment-disclosure", self.config.id_prefix))
            .text_size(px(LABEL_SIZE))
            .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
            .text_color(theme.text_muted)
            .child(self.status.attachment_disclosure.unwrap_or(
                "This file is sent to your provider and saved in this chat when you send.",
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

    fn attachment_chip(
        &self,
        name: &str,
        attachment: std::sync::Arc<crate::runtime_data::PendingAttachment>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let id = format!("{}.attachment-remove", self.config.id_prefix);
        let listener = Self::emit(cx, ComposerEvent::RemoveAttachment(attachment));
        let click_handler = listener.clone();
        let disabled = self.status.attachment_busy || self.status.sending;
        let button = crate::components::action_button(
            id.clone(),
            crate::components::ActionVariant::Icon,
            crate::components::ActionSize::Default,
        )
        .accessibility_id(id)
        .accessibility_label("Remove attachment")
        .tooltip("Remove file")
        .icon(IconName::Close)
        .disabled(disabled)
        .tab_stop(false)
        .on_click(move |event, window, cx| click_handler(event, window, cx))
        .into_any_element();
        let remove_control = crate::theme::round_focus_ring(
            button,
            &self.focus.remove_attachment,
            window,
            cx,
            (CONTROL_HEIGHT, CONTROL_HEIGHT_SM),
        );
        let remove_control = if disabled {
            remove_control
        } else {
            Self::focusable_control(remove_control, &listener)
        };
        let remove_selector = format!("{}.attachment-remove", self.config.id_prefix);
        let remove = div()
            .ml_auto()
            .debug_selector(move || remove_selector.clone())
            .child(remove_control)
            .into_any_element();
        let tooltip_name = name.to_owned();
        let label = div()
            .id(format!("{}.attachment-name", self.config.id_prefix))
            .min_w_0()
            .max_w(px(COMPOSER_ATTACHMENT_NAME_WIDTH))
            .flex_1()
            .truncate()
            .text_size(px(crate::theme::BODY_SIZE))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .managed_tooltip(move |window, cx| Tooltip::new(tooltip_name.clone()).build(window, cx))
            .child(name.to_owned())
            .test_support();
        let chip = crate::components::outlined_surface(
            div().id(format!("{}.attachment-chip", self.config.id_prefix)),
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
        #[cfg(target_os = "macos")]
        let chip = chip.when(
            self.status.glow == super::ComposerGlow::Hull && super::control_glass::enabled(window),
            |chip| {
                chip.bg(theme.raised.opacity(0.))
                    .child(super::control_glass::backplate(
                        format!("{}.attachment-glass", self.config.id_prefix),
                        CONTROL_RADIUS,
                    ))
            },
        );
        chip.test_support().into_any_element()
    }

    pub(super) fn surface(
        &self,
        editor_height: gpui::Pixels,
        window: &Window,
        voice_busy: bool,
        status_messages: Vec<gpui::AnyElement>,
        attachment_tray: Option<AnyElement>,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let editor_focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let keyboard_ring = outline::keyboard_ring_visible(
            self.status.glow,
            editor_focused && window.last_input_was_keyboard(),
        );
        div()
            .id(format!("{}.surface", self.config.id_prefix))
            .debug_selector(|| "composer-surface".into())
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
            .when(keyboard_ring, |surface| {
                surface.border_2().border_color(theme.accent)
            })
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
                outline::GlowLevel::of(self.status.glow, editor_focused),
                // The neutral edge would paint over the inner pixel of the focus ring.
                (!keyboard_ring).then_some(theme.border),
                theme.raised,
            ))
            .children(status_messages)
            .child(
                Textarea::new(&self.editor)
                    .token(|token, _, cx| {
                        let theme = cx.hull_theme();
                        InputToken::new(token)
                            .h(px(SKILL_TOKEN_HEIGHT))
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
                    .h(editor_height)
                    .w_full()
                    .text_size(px(crate::theme::LARGE_BODY_SIZE))
                    .text_color(theme.text)
                    .accessibility_id(format!("{}.input", self.config.id_prefix))
                    .aria_label(self.status.input_label.clone()),
            )
            .children(attachment_tray)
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
