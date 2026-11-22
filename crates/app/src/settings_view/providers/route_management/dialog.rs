use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::Button,
    dialog::{Confirm, Dialog, DialogContent},
    h_flex,
    input::{Input, InputContentType},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement,
};
use hull_runtime::ProviderRouteSetupKind;

use crate::{
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, BODY_SIZE, CONTROL_HEIGHT, META_SIZE, TITLE_SIZE, spacing},
};

use super::{AddDialogDisplay, RouteManagement};

const ADD_PROVIDER_DIALOG_WIDTH: f32 = 504.0;
const PROVIDER_CHOOSER_DIALOG_HEIGHT: f32 = 416.0;
const OPENAI_COMPATIBLE_DIALOG_HEIGHT: f32 = 483.0;
const OPENAI_COMPATIBLE_INPUT_HEIGHT: f32 = 27.0;
const MODEL_LOOKUP_BUTTON_WIDTH: f32 = 120.0;
const PROVIDER_DIALOG_CANCEL_BUTTON_WIDTH: f32 = 68.0;
const PROVIDER_DIALOG_ADD_BUTTON_WIDTH: f32 = 120.0;
const PROVIDER_DIALOG_ACTION_HEIGHT: f32 = CONTROL_HEIGHT;

pub(super) fn render_add_dialog(
    route_management: &RouteManagement,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let enabled = route_management.can_add_route();
    let display = route_management.dialog_display();
    let weak_content = cx.weak_entity();
    let weak_close = weak_content.clone();
    let pointer_display = display.clone();
    let pointer_content = weak_content.clone();
    let pointer_close = weak_close.clone();
    let keyboard_display = display;
    let keyboard_content = weak_content;
    let keyboard_close = weak_close;
    let trigger = Button::new("settings-provider-add")
        .label("Add provider")
        .small()
        .disabled(!enabled)
        .on_click(move |event, window, app| {
            if !matches!(event, gpui::ClickEvent::Keyboard(_))
                || gpui_component::WindowExt::has_active_dialog(window, app)
            {
                return;
            }
            open_add_dialog(
                window,
                app,
                keyboard_display.clone(),
                keyboard_content.clone(),
                keyboard_close.clone(),
            );
        });
    // The component trigger omits title/footer on pointer open. Use the full builder
    // for both activation paths.
    gpui_kit::base::DialogTrigger::new(trigger)
        .on_open(move |window, app| {
            open_add_dialog(
                window,
                app,
                pointer_display.clone(),
                pointer_content.clone(),
                pointer_close.clone(),
            );
        })
        .into_any_element()
}

fn open_add_dialog(
    window: &mut gpui::Window,
    app: &mut App,
    display: AddDialogDisplay,
    weak_content: gpui::WeakEntity<SettingsView>,
    weak_close: gpui::WeakEntity<SettingsView>,
) {
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, _window, app| {
        let current = weak_content.update(app, |view, _cx| {
            let route_management = &view.provider_profiles.route_management;
            (
                route_management.dialog_display(),
                route_management.can_add_route(),
            )
        });
        let (display, enabled) = current.unwrap_or_else(|_| (display.clone(), false));
        let footer = render_dialog_footer(&display, enabled, weak_content.clone(), app);
        configured_add_dialog(dialog, display, footer, &weak_content, weak_close.clone())
    });
}

fn configured_add_dialog(
    dialog: Dialog,
    display: AddDialogDisplay,
    footer: AnyElement,
    weak_content: &gpui::WeakEntity<SettingsView>,
    weak_close: gpui::WeakEntity<SettingsView>,
) -> Dialog {
    let content_entity = weak_content.clone();
    let dialog = dialog.width(px(ADD_PROVIDER_DIALOG_WIDTH));
    let dialog = match display.provider.as_ref() {
        None => dialog
            .h(px(PROVIDER_CHOOSER_DIALOG_HEIGHT))
            .pt(px(spacing::LG - spacing::XXS / 2.0))
            .pb(px(spacing::LG)),
        Some(ProviderRouteSetupKind::OpenAiCompatible) => dialog
            .h(px(OPENAI_COMPATIBLE_DIALOG_HEIGHT))
            .pt(px(spacing::LG - spacing::XXS / 2.0))
            .pb(px(spacing::LG)),
        Some(_) => dialog,
    };
    dialog
        // Both approved provider frames use Cancel, without a separate close control.
        .close_button(false)
        .footer(footer)
        .content(move |content, _window, app| {
            render_add_content(content, &display, &content_entity, app)
        })
        // Enter activates the focused provider choice; it must not confirm-close this chooser.
        .on_ok(|_, _, _| false)
        .on_close(move |_, window, app| {
            weak_close
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .close_add(window, cx)
                })
                .ok();
        })
}

fn setup_fields_present(display: &AddDialogDisplay, cx: &App) -> bool {
    let has_key = display
        .api_key
        .as_ref()
        .is_some_and(|input| !input.read(cx).value().trim().is_empty());
    let has_server = display
        .server_url
        .as_ref()
        .is_some_and(|input| !input.read(cx).value().trim().is_empty());
    match display.provider {
        Some(ProviderRouteSetupKind::OpenAiCompatible) => has_server,
        Some(_) => has_key,
        None => false,
    }
}

fn render_add_content(
    content: DialogContent,
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> DialogContent {
    let (title, subtitle) = dialog_heading(display.provider);
    let frame_layout = display
        .provider
        .as_ref()
        .is_none_or(|provider| matches!(provider, ProviderRouteSetupKind::OpenAiCompatible));
    let title_size = if frame_layout { TITLE_SIZE } else { BODY_SIZE };
    let subtitle_size = if frame_layout { BODY_SIZE } else { META_SIZE };
    let body = if let Some(provider) = display.provider {
        render_setup(&provider, display, weak, cx)
    } else {
        super::choices::render_provider_choices(weak, cx)
    };
    let content_gap = match display.provider {
        None => spacing::LG - spacing::XXS,
        Some(ProviderRouteSetupKind::OpenAiCompatible) => spacing::MD + spacing::XXXS,
        Some(_) => spacing::MD,
    };
    content
        .gap(px(content_gap))
        .pl(px(spacing::LG))
        .pr(px(spacing::LG))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .child(
                    div()
                        .text_size(px(title_size))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(subtitle_size))
                        .text_color(cx.hull_theme().text_muted)
                        .child(subtitle),
                ),
        )
        .child(div().w_full().flex_1().overflow_y_scrollbar().child(body))
}

fn dialog_heading(provider: Option<ProviderRouteSetupKind>) -> (&'static str, &'static str) {
    match provider {
        None => ("Add provider", "Choose a provider to connect."),
        Some(ProviderRouteSetupKind::OpenAiCompatible) => (
            "Add OpenAI-compatible provider",
            "Connect a local server or compatible API.",
        ),
        Some(provider) => (setup_title(provider), "Connect with an API key."),
    }
}

fn render_dialog_footer(
    display: &AddDialogDisplay,
    enabled: bool,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> AnyElement {
    let frame_layout = display
        .provider
        .as_ref()
        .is_none_or(|provider| matches!(provider, ProviderRouteSetupKind::OpenAiCompatible));
    let compact = !frame_layout;
    let cancel = render_cancel_button(weak.clone(), compact);
    let mut footer = h_flex()
        .w_full()
        .justify_end()
        .gap(px(spacing::SM))
        .child(cancel);
    if display.provider.is_some() {
        footer = footer.child(render_add_provider_button(display, enabled, weak, compact));
    }
    let divider = if frame_layout {
        div().w(px(ADD_PROVIDER_DIALOG_WIDTH))
    } else {
        div().w_full()
    };
    let horizontal_padding = if frame_layout {
        spacing::MD
    } else {
        spacing::LG
    };
    divider
        .mx(px(-spacing::LG))
        .border_t_1()
        .border_color(cx.hull_theme().border)
        .child(footer.px(px(horizontal_padding)).pt(px(if frame_layout {
            spacing::LG
        } else {
            spacing::SM
        })))
        .into_any_element()
}

fn render_cancel_button(weak: gpui::WeakEntity<SettingsView>, compact: bool) -> AnyElement {
    let cancel_weak = weak.clone();
    let cancel_action_weak = weak;
    let button = Button::new("provider-add-cancel").label("Cancel").outline();
    let button = if compact {
        button.small()
    } else {
        button
            .w(px(PROVIDER_DIALOG_CANCEL_BUTTON_WIDTH))
            .h(px(PROVIDER_DIALOG_ACTION_HEIGHT))
    };
    let button = button.on_click(move |_, window, app| {
        cancel_weak
            .update(app, |view, cx| {
                view.provider_profiles
                    .route_management
                    .close_add(window, cx);
            })
            .ok();
        gpui_component::WindowExt::close_dialog(window, app);
    });
    div()
        .on_action(move |_: &Confirm, window, app| {
            cancel_action_weak
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .close_add(window, cx);
                })
                .ok();
            gpui_component::WindowExt::close_dialog(window, app);
            app.stop_propagation();
        })
        .child(button)
        .into_any_element()
}

fn render_add_provider_button(
    display: &AddDialogDisplay,
    enabled: bool,
    weak: gpui::WeakEntity<SettingsView>,
    compact: bool,
) -> Button {
    let submit_weak = weak;
    let button = Button::new("provider-add-submit")
        .label("Add provider")
        .accessibility_label("Add provider with selected model");
    let button = if compact {
        button.small()
    } else {
        button
            .w(px(PROVIDER_DIALOG_ADD_BUTTON_WIDTH))
            .h(px(PROVIDER_DIALOG_ACTION_HEIGHT))
    };
    button
        .disabled(!enabled || display.previewing || display.selected_model_id.is_none())
        .on_click(move |_, window, app| {
            let should_close = submit_weak
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .start_add(window, cx)
                })
                .unwrap_or(false);
            if should_close {
                gpui_component::WindowExt::close_dialog(window, app);
            }
        })
}

fn render_find_models_button(
    display: &AddDialogDisplay,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &App,
) -> Button {
    let can_check = setup_fields_present(display, cx);
    Button::new("provider-find-models")
        .w(px(MODEL_LOOKUP_BUTTON_WIDTH))
        .label(if display.previewing {
            "Checking…"
        } else {
            "Find models"
        })
        .small()
        .outline()
        .disabled(!can_check || display.previewing)
        .on_click(move |_, _, app| {
            weak.update(app, |view, cx| {
                view.provider_profiles.route_management.start_preview(cx);
            })
            .ok();
        })
}

fn render_setup(
    provider: &ProviderRouteSetupKind,
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> AnyElement {
    let busy = display.previewing;
    let mut form = div().w_full().flex().flex_col().gap(px(spacing::MD));
    if let Some(server_fields) = render_server_fields(*provider, display, busy, cx) {
        form = form.child(server_fields);
    }
    if let Some(key_fields) = render_api_key_fields(*provider, display, busy, cx) {
        form = form.child(key_fields);
    }
    form = form.child(render_model_field(display, weak, cx));
    if let Some(message) = render_preview_message(display, cx) {
        form = form.child(message);
    }
    form.into_any_element()
}

fn render_server_fields(
    provider: ProviderRouteSetupKind,
    display: &AddDialogDisplay,
    busy: bool,
    cx: &mut App,
) -> Option<AnyElement> {
    if !matches!(provider, ProviderRouteSetupKind::OpenAiCompatible) {
        return None;
    }
    let server = display.server_url.as_ref()?;
    let theme = cx.hull_theme();
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(div().text_size(px(BODY_SIZE)).child("Server URL"))
            .child(gpui::Styled::h(
                Input::new(server)
                    .w_full()
                    .aria_label("Server URL")
                    .content_type(InputContentType::Url)
                    .disabled(busy),
                px(OPENAI_COMPATIBLE_INPUT_HEIGHT),
            ))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(spacing::MD))
                    .text_color(theme.text_muted)
                    .child("Enter a URL to find models. Use HTTPS, or HTTP on localhost or 127.0.0.1 with a port. No credentials, query, or fragment."),
            )
            .into_any_element(),
    )
}

fn render_api_key_fields(
    provider: ProviderRouteSetupKind,
    display: &AddDialogDisplay,
    busy: bool,
    cx: &mut App,
) -> Option<AnyElement> {
    let key = display.api_key.as_ref()?;
    let required = !matches!(provider, ProviderRouteSetupKind::OpenAiCompatible);
    let theme = cx.hull_theme();
    let input = Input::new(key)
        .w_full()
        .aria_label("API key")
        .content_type(InputContentType::Password)
        .disabled(busy);
    let input = if matches!(provider, ProviderRouteSetupKind::OpenAiCompatible) {
        gpui::Styled::h(input, px(OPENAI_COMPATIBLE_INPUT_HEIGHT))
    } else {
        input
    };
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(if required { META_SIZE } else { BODY_SIZE }))
                    .child(if required {
                        "API key"
                    } else {
                        "API key (optional)"
                    }),
            )
            .child(input)
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .when(!required, |element| element.line_height(px(spacing::MD)))
                    .text_color(theme.text_muted)
                    .child("Cancel discards the entered key."),
            )
            .into_any_element(),
    )
}

fn render_model_field(
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> AnyElement {
    let select = render_model_selector(display, weak);
    let find = render_find_models_button(display, weak.clone(), cx);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(
                    if matches!(
                        display.provider,
                        Some(ProviderRouteSetupKind::OpenAiCompatible)
                    ) {
                        BODY_SIZE
                    } else {
                        META_SIZE
                    },
                ))
                .child("Model"),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(spacing::SM))
                .child(div().flex_1().min_w_0().child(select))
                .child(find),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .when(
                    matches!(
                        display.provider,
                        Some(ProviderRouteSetupKind::OpenAiCompatible)
                    ),
                    |element| element.line_height(px(spacing::MD)),
                )
                .text_color(cx.hull_theme().text_muted)
                .child(model_discovery_note(display.provider)),
        )
        .into_any_element()
}

fn render_model_selector(
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
) -> impl IntoElement {
    let placeholder = if display.models.is_empty() {
        "Find models first"
    } else {
        "Select a model"
    };
    let selected = display.selected_model_id.as_deref().unwrap_or(placeholder);
    let model_ids = display.models.clone();
    let selection_weak = weak.clone();
    Button::new("provider-model-select")
        .w_full()
        .min_w_0()
        .small()
        .outline()
        .disabled(model_ids.is_empty() || display.previewing)
        .accessibility_label(format!("Model: {selected}"))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(selected.to_owned())
                .child(Icon::new(IconName::ChevronDown).size(px(META_SIZE))),
        )
        .dropdown_menu(move |mut menu, _, _| {
            for model in &model_ids {
                let model_id = model.clone();
                let model_weak = selection_weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(model.clone()).on_click(move |_, _, app| {
                        model_weak
                            .update(app, |view, cx| {
                                view.provider_profiles
                                    .route_management
                                    .select_model(model_id.clone(), cx);
                            })
                            .ok();
                    }),
                );
            }
            menu
        })
}
fn model_discovery_note(provider: Option<ProviderRouteSetupKind>) -> &'static str {
    if matches!(provider, Some(ProviderRouteSetupKind::OpenAiCompatible)) {
        "Finding models sends any entered key to this server. It does not save the provider or key."
    } else {
        "Finding models sends the key to the provider API. It does not save the provider or key."
    }
}

fn render_preview_message(display: &AddDialogDisplay, cx: &mut App) -> Option<AnyElement> {
    let message = display.preview_message?;
    let theme = cx.hull_theme();
    Some(
        div()
            .text_size(px(META_SIZE))
            .text_color(if display.preview_message_is_error {
                theme.status_error
            } else {
                theme.text_muted
            })
            .child(message)
            .into_any_element(),
    )
}

fn setup_title(provider: ProviderRouteSetupKind) -> &'static str {
    match provider {
        ProviderRouteSetupKind::OpenAiApiKey => "Add OpenAI with an API key",
        ProviderRouteSetupKind::AnthropicApiKey => "Add Anthropic with an API key",
        ProviderRouteSetupKind::OpenRouterApiKey => "Add OpenRouter with an API key",
        ProviderRouteSetupKind::OpenAiCompatible => "Add an OpenAI-compatible provider",
    }
}
