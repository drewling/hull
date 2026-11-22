use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Styled, div,
    prelude::*, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
    button::{Button, ButtonVariants},
    dialog::{Confirm, Dialog, DialogContent},
    h_flex,
    input::{Input, InputContentType},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement,
};
use hull_runtime::ProviderRouteSetupKind;

use crate::{
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing},
};

use super::{AddDialogDisplay, RouteManagement};

const ADD_PROVIDER_DIALOG_WIDTH: f32 = 504.0;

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
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, _, _| {
        configured_add_dialog(
            dialog,
            display.clone(),
            weak_content.clone(),
            weak_close.clone(),
        )
    });
}

fn configured_add_dialog(
    dialog: Dialog,
    display: AddDialogDisplay,
    weak_content: gpui::WeakEntity<SettingsView>,
    weak_close: gpui::WeakEntity<SettingsView>,
) -> Dialog {
    let content_entity = weak_content.clone();
    dialog
        .width(px(ADD_PROVIDER_DIALOG_WIDTH))
        .content(move |content, _window, app| {
            let current = weak_content.update(app, |view, _cx| {
                let route_management = &view.provider_profiles.route_management;
                let enabled = route_management.can_add_route();
                (route_management.dialog_display(), enabled)
            });
            let (display, enabled) = current.unwrap_or_else(|_| (display.clone(), false));
            render_add_content(content, &display, enabled, content_entity.clone(), app)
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
    enabled: bool,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> DialogContent {
    let (title, subtitle) = dialog_heading(display.provider);
    let body = if let Some(provider) = display.provider {
        render_setup(&provider, display, &weak, cx)
    } else {
        render_provider_choices(&weak, cx)
    };
    content
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().text_muted)
                        .child(subtitle),
                ),
        )
        .child(div().w_full().flex_1().overflow_y_scrollbar().child(body))
        .child(render_dialog_footer(display, enabled, weak, cx))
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
    let theme = cx.hull_theme();
    let cancel_weak = weak.clone();
    let cancel_action_weak = weak.clone();
    let cancel = Button::new("provider-add-cancel")
        .label("Cancel")
        .small()
        .outline()
        .on_click(move |_, window, app| {
            cancel_weak
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .close_add(window, cx);
                })
                .ok();
            gpui_component::WindowExt::close_dialog(window, app);
        });
    let cancel = div()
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
        .child(cancel);
    let footer = h_flex()
        .w_full()
        .justify_end()
        .gap(px(spacing::SM))
        .child(cancel);
    let footer = if display.provider.is_some() {
        let submit_weak = weak;
        let submit = Button::new("provider-add-submit")
            .label("Add provider")
            .accessibility_label("Add provider with selected model")
            .small()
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
            });
        footer.child(submit)
    } else {
        footer
    };
    div()
        .w_full()
        .mx(px(-spacing::MD))
        .border_t_1()
        .border_color(theme.border)
        .child(footer.px(px(spacing::MD)).pt(px(spacing::SM)))
        .into_any_element()
}

fn render_find_models_button(
    display: &AddDialogDisplay,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &App,
) -> Button {
    let can_check = setup_fields_present(display, cx);
    Button::new("provider-find-models")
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

fn render_provider_choices(weak: &gpui::WeakEntity<SettingsView>, cx: &mut App) -> AnyElement {
    let theme = cx.hull_theme();
    let choices = [
        (
            ProviderRouteSetupKind::OpenAiApiKey,
            "OpenAI",
            "Connect with an API key",
        ),
        (
            ProviderRouteSetupKind::AnthropicApiKey,
            "Anthropic",
            "Connect with an API key",
        ),
        (
            ProviderRouteSetupKind::OpenRouterApiKey,
            "OpenRouter",
            "Access models through OpenRouter",
        ),
        (
            ProviderRouteSetupKind::OpenAiCompatible,
            "OpenAI-compatible",
            "Local servers and compatible APIs",
        ),
    ];
    let rows = choices
        .into_iter()
        .enumerate()
        .map(|(index, (provider, title, description))| {
            render_provider_choice(index, provider, title, description, weak.clone(), theme)
        });
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .children(rows)
        .into_any_element()
}

fn render_provider_choice(
    index: usize,
    provider: ProviderRouteSetupKind,
    title: &'static str,
    description: &'static str,
    weak: gpui::WeakEntity<SettingsView>,
    theme: crate::theme::Theme,
) -> AnyElement {
    let keyboard_weak = weak.clone();
    let button = Button::new(format!("provider-choice-{}", provider_key(provider)))
        .w_full()
        .h_auto()
        .px(px(spacing::SM))
        .py(px(spacing::SM))
        .when(index > 0, |button| {
            button.border_t_1().border_color(theme.border)
        })
        .ghost()
        .accessibility_label(format!("{title}. {description}"))
        .child(provider_choice_content(title, description, theme))
        .on_click(move |_, window, app| {
            weak.update(app, |view, cx| {
                view.provider_profiles
                    .route_management
                    .choose_provider(provider, window, cx);
            })
            .ok();
        });
    // The dialog's Confirm action consumes Enter, so route it to the focused choice first.
    div()
        .w_full()
        .on_action(move |_: &Confirm, window, app| {
            keyboard_weak
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .choose_provider(provider, window, cx);
                })
                .ok();
            app.stop_propagation();
        })
        .child(button)
        .into_any_element()
}

fn provider_choice_content(
    title: &'static str,
    description: &'static str,
    theme: crate::theme::Theme,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(spacing::XXXS))
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(description),
                ),
        )
        .child(Icon::new(IconName::ChevronRight).size(px(META_SIZE)))
        .into_any_element()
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
            .child(div().text_size(px(META_SIZE)).child("Server URL"))
            .child(
                Input::new(server)
                    .w_full()
                    .aria_label("Server URL")
                    .content_type(InputContentType::Url)
                    .disabled(busy),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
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
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(div().text_size(px(META_SIZE)).child(if required {
                "API key"
            } else {
                "API key (optional)"
            }))
            .child(
                Input::new(key)
                    .w_full()
                    .aria_label("API key")
                    .content_type(InputContentType::Password)
                    .disabled(busy),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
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
        .child(div().text_size(px(META_SIZE)).child("Model"))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(spacing::SM))
                .child(select)
                .child(find),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(cx.hull_theme().text_muted)
                .child(model_discovery_note(display.provider)),
        )
        .into_any_element()
}

fn render_model_selector(
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
) -> impl IntoElement {
    let selected = display
        .selected_model_id
        .as_deref()
        .unwrap_or("Find models first");
    let model_ids = display.models.clone();
    let selection_weak = weak.clone();
    Button::new("provider-model-select")
        .flex_1()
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

fn provider_key(provider: ProviderRouteSetupKind) -> &'static str {
    match provider {
        ProviderRouteSetupKind::OpenAiApiKey => "openai",
        ProviderRouteSetupKind::AnthropicApiKey => "anthropic",
        ProviderRouteSetupKind::OpenRouterApiKey => "openrouter",
        ProviderRouteSetupKind::OpenAiCompatible => "compatible",
    }
}

fn setup_title(provider: ProviderRouteSetupKind) -> &'static str {
    match provider {
        ProviderRouteSetupKind::OpenAiApiKey => "Add OpenAI with an API key",
        ProviderRouteSetupKind::AnthropicApiKey => "Add Anthropic with an API key",
        ProviderRouteSetupKind::OpenRouterApiKey => "Add OpenRouter with an API key",
        ProviderRouteSetupKind::OpenAiCompatible => "Add an OpenAI-compatible provider",
    }
}
