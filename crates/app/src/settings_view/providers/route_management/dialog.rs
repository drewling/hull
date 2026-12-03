use crate::components::{apply_action_variant, focus_reveal_region, reveal_focused};
use gpui::{
    AnyElement, App, Context, Focusable as _, InteractiveElement as _, IntoElement, ParentElement,
    Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable, ElementExt as _, FocusableExt as _, Sizable, StyledExt as _,
    button::Button,
    dialog::{Confirm, Dialog, DialogContent, DialogFooter},
    h_flex,
    input::{Input, InputContentType},
    scroll::ScrollableElement,
};
use hull_runtime::ProviderRouteSetupKind;

use crate::{
    settings_view::SettingsView,
    theme::{
        ActiveHullTheme as _, BODY_SIZE, META_SIZE, RELAXED_LINE_HEIGHT,
        SETTINGS_ROW_META_LINE_HEIGHT, spacing,
    },
};

use super::{AddDialogDisplay, RouteManagement};

const PROVIDER_ADD_WIDTH: f32 = 120.0;
const PROVIDER_CHOICE_MIN_HEIGHT: f32 = 56.0;

pub(in crate::settings_view::providers) fn render_add_dialog(
    route_management: &RouteManagement,
    _glass: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let enabled = route_management.can_add_route();
    let radius = crate::theme::CONTROL_HEIGHT / 2.;
    let display = route_management.dialog_display();
    let weak_content = cx.weak_entity();
    let weak_close = weak_content.clone();
    let pointer_display = display.clone();
    let pointer_content = weak_content.clone();
    let pointer_close = weak_close.clone();
    let keyboard_display = display;
    let keyboard_content = weak_content;
    let keyboard_close = weak_close;
    let trigger = crate::components::action_button(
        "settings-provider-add",
        crate::components::ActionVariant::Primary,
        crate::components::ActionSize::Default,
    )
    .label("Add provider")
    .glass()
    .w(px(PROVIDER_ADD_WIDTH))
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
    #[cfg(target_os = "macos")]
    let trigger = if enabled && _glass {
        div()
            .relative()
            .child(
                trigger
                    .bg(gpui::transparent_black())
                    .text_color(cx.hull_theme().text),
            )
            .child(crate::composer_pill::control_glass::backplate(
                "settings-provider-add-glass".to_owned(),
                radius,
            ))
            .into_any_element()
    } else {
        trigger.into_any_element()
    };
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
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, _, app| {
        configured_add_dialog(
            dialog,
            display.clone(),
            weak_content.clone(),
            weak_close.clone(),
            app,
        )
    });
}

fn configured_add_dialog(
    dialog: Dialog,
    display: AddDialogDisplay,
    weak_content: gpui::WeakEntity<SettingsView>,
    weak_close: gpui::WeakEntity<SettingsView>,
    app: &mut App,
) -> Dialog {
    let current = weak_content.update(app, |view, _cx| {
        let route_management = &view.provider_profiles.route_management;
        (
            route_management.dialog_display(),
            route_management.can_add_route(),
        )
    });
    let (display, enabled) = current.unwrap_or((display, false));
    let title = display.provider.map_or("Add provider", setup_title);
    let mut footer =
        DialogFooter::new().child(crate::components::dialog_close_action("Cancel", false));
    if display.provider.is_some() {
        footer = footer.child(render_submit_action(
            &display,
            enabled,
            weak_content.clone(),
            app,
        ));
    }
    let back = display
        .provider
        .map(|_| render_back_button(weak_content.clone(), &display));
    dialog
        .when_some(back, |dialog, back| {
            dialog.header(h_flex().w_full().justify_start().child(back))
        })
        .title(title)
        .width(px(crate::components::STANDARD_DIALOG_WIDTH))
        .px(px(spacing::LG))
        .content(move |content, _window, app| {
            render_add_content(content, &display, weak_content.clone(), app)
        })
        // Enter activates the focused provider choice; it must not confirm-close this chooser.
        .confirm_on_enter(false)
        .on_ok(|_, _, _| false)
        .footer(footer)
        .on_close(move |_, window, app| {
            weak_close
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .reset_add_form(window, cx)
                })
                .ok();
        })
}

fn submit_label(display: &AddDialogDisplay) -> &'static str {
    if !display.models.is_empty() {
        "Add provider"
    } else if display.previewing {
        "Checking…"
    } else {
        "Find models"
    }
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
    weak: gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> DialogContent {
    let body = if let Some(provider) = display.provider {
        render_setup(&provider, display, &weak, cx)
    } else {
        render_provider_choices(&weak, cx)
    };
    content.min_h_0().overflow_hidden().child(
        div()
            .w_full()
            .flex_1()
            .overflow_y_scrollbar()
            .scroll_handle(&display.scroll)
            .child(body),
    )
}

fn render_submit_action(
    display: &AddDialogDisplay,
    enabled: bool,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> Button {
    let can_submit = if display.models.is_empty() {
        setup_fields_present(display, cx)
    } else {
        display.selected_model_id.is_some()
    };
    let form = display.server_url.as_ref().map(|input| input.entity_id());
    let selected = display.selected_model_id.clone();
    let preview_focus = display
        .model_focus
        .first()
        .map(|(focus, _, _)| focus.clone());
    let checking = display.models.is_empty();
    let rendered_enabled = enabled && !display.previewing && can_submit;
    crate::components::action_button(
        "provider-add-submit",
        crate::components::ActionVariant::Primary,
        crate::components::ActionSize::Default,
    )
    .label(submit_label(display))
    .accessibility_label(if display.previewing {
        "Checking…"
    } else if display.models.is_empty() {
        "Check provider models"
    } else {
        "Add selected provider route"
    })
    .when(display.previewing, |button| button.role(gpui::Role::Status))
    .disabled(!rendered_enabled)
    .on_click(move |_, window, app| {
        let should_close = weak
            .update(app, |view, cx| {
                let management = &mut view.provider_profiles.route_management;
                let current = management.flow.as_ref().is_some_and(|flow| {
                    if flow.previewing || Some(flow.server_url.entity_id()) != form {
                        return false;
                    }
                    if checking {
                        flow.model_focus.is_empty()
                            && setup_fields_present(&management.dialog_display(), cx)
                    } else {
                        flow.selected_model_id == selected
                            && preview_focus.is_some()
                            && flow.model_focus.first().map(|(focus, _, _)| focus)
                                == preview_focus.as_ref()
                    }
                });
                if rendered_enabled && management.can_add_route() && current {
                    management.submit_add_step(window, cx)
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if should_close {
            gpui_component::WindowExt::close_dialog(window, app);
        }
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
            div()
                .relative()
                .w_full()
                .child(render_provider_choice(
                    provider,
                    title,
                    description,
                    weak.clone(),
                    cx,
                ))
                .when(index > 0, |row| {
                    row.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(1.))
                            .bg(theme.border),
                    )
                })
        });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_color(theme.text_muted)
                .child("Choose an API-key or keyless route. Subscription sign-in stays separate."),
        )
        .child(div().w_full().flex().flex_col().children(rows))
        .into_any_element()
}

fn render_provider_choice(
    provider: ProviderRouteSetupKind,
    title: &'static str,
    description: &'static str,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &App,
) -> AnyElement {
    use crate::components::{ActionVariant, apply_action_variant};

    let theme = cx.hull_theme();
    let keyboard_weak = weak.clone();
    let button = Button::new(format!("provider-choice-{}", provider_key(provider)));
    let button = apply_action_variant(button, ActionVariant::Ghost)
        .focus_ring(false)
        .focus_visible({
            let ring = crate::theme::inset_focus_shadow(cx, px(spacing::XXXS));
            move |style| style.shadow(vec![ring])
        })
        .w_full()
        .h_auto()
        .min_h(px(PROVIDER_CHOICE_MIN_HEIGHT))
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .accessibility_label(format!("{title}. {description}"))
        .child(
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
                                .text_size(px(crate::theme::LARGE_BODY_SIZE))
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
                .child(
                    gpui_component::Icon::new(gpui_component::IconName::ChevronRight)
                        .size(px(crate::theme::INLINE_ICON_SIZE))
                        .text_color(theme.text_muted),
                ),
        )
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

fn render_setup(
    provider: &ProviderRouteSetupKind,
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> AnyElement {
    let busy = display.previewing;
    let mut basic_fields = div().w_full().flex().flex_col().gap(px(spacing::LG)).when(
        matches!(provider, ProviderRouteSetupKind::OpenAiCompatible) && display.models.is_empty(),
        |form| {
            form.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child("Connect a local server or compatible API."),
            )
        },
    );
    if let Some(server_fields) = render_server_fields(*provider, display, busy, cx) {
        basic_fields = basic_fields.child(server_fields);
    }
    if let Some(key_fields) = render_api_key_fields(*provider, display, busy, cx) {
        basic_fields = basic_fields.child(key_fields);
    }
    let mut form = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(basic_fields);
    if let Some(model_list) = render_model_list(display, weak) {
        form = form.child(model_list);
    }
    if let Some(message) = render_preview_message(display, cx) {
        form = form.child(message);
    }
    form.into_any_element()
}

fn render_back_button(weak: gpui::WeakEntity<SettingsView>, display: &AddDialogDisplay) -> Button {
    let form = display.server_url.as_ref().map(|input| input.entity_id());
    crate::components::action_button(
        "provider-add-back",
        crate::components::ActionVariant::Ghost,
        crate::components::ActionSize::Small,
    )
    .label("Back")
    .accessibility_label("Back to providers")
    .icon(gpui_component::IconName::ChevronLeft)
    .disabled(display.previewing)
    .on_click(move |_, window, app| {
        weak.update(app, |view, cx| {
            let management = &mut view.provider_profiles.route_management;
            if management
                .flow
                .as_ref()
                .is_some_and(|flow| Some(flow.server_url.entity_id()) == form && !flow.previewing)
            {
                management.reset_add_form(window, cx);
            }
        })
        .ok();
    })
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
            .gap(px(spacing::ICON_GAP))
            .child(
                div()
                    .debug_selector(|| "provider-server-label".into())
                    .text_size(px(BODY_SIZE))
                    .line_height(px(RELAXED_LINE_HEIGHT))
                    .child("Server URL"),
            )
            .child(
                div().w_full().on_prepaint(reveal_focused(
                    display.scroll.clone(),
                    server.read(cx).focus_handle(cx),
                    display.server_was_focused.clone(),
                ))
                .child(crate::components::text_input_state(
                    Input::new(server)
                        .w_full()
                        .aria_label("Server URL")
                        .content_type(InputContentType::Url),
                    busy,
                    false,
                    cx,
                )),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child("Use HTTPS, or HTTP on localhost or 127.0.0.1 with a port. No credentials, query, or fragment."),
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
            .gap(px(spacing::ICON_GAP))
            .child(
                div()
                    .debug_selector(|| "provider-key-label".into())
                    .text_size(px(BODY_SIZE))
                    .line_height(px(RELAXED_LINE_HEIGHT))
                    .child(if required {
                        "API key"
                    } else {
                        "API key (optional)"
                    }),
            )
            .child(
                div().w_full().on_prepaint(reveal_focused(
                    display.scroll.clone(),
                    key.read(cx).focus_handle(cx),
                    display.key_was_focused.clone(),
                ))
                .debug_selector(|| "provider-key-input".into())
                .child(crate::components::text_input_state(
                    Input::new(key)
                        .w_full()
                        .aria_label("API key")
                        .content_type(InputContentType::Password),
                    busy,
                    false,
                    cx,
                )),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(if required {
                        "Finding models sends the key to the provider API. The key is not saved until you add a model."
                    } else {
                        "Finding models sends the key to this server. The key is not saved until you add a model."
                    }),
            )
            .into_any_element(),
    )
}

fn render_model_list(
    display: &AddDialogDisplay,
    weak: &gpui::WeakEntity<SettingsView>,
) -> Option<AnyElement> {
    if display.models.is_empty() {
        return None;
    }
    let rows = display
        .models
        .iter()
        .enumerate()
        .map(|(index, model)| render_model_choice(index, model, display, weak.clone()));
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .line_height(px(RELAXED_LINE_HEIGHT))
                    .font_semibold()
                    .child("Available models"),
            )
            .child(
                div()
                    .id("provider-preview-models")
                    .w_full()
                    .px(px(spacing::XXS))
                    .h(px(match display.models.len() {
                        1 => 28.,
                        2 => 56.,
                        _ => 84.,
                    }))
                    .overflow_y_scrollbar()
                    .scroll_handle(&display.model_scroll)
                    .children(rows),
            )
            .into_any_element(),
    )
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

fn render_model_choice(
    index: usize,
    model: &str,
    display: &AddDialogDisplay,
    weak: gpui::WeakEntity<SettingsView>,
) -> AnyElement {
    let selected = display.selected_model_id.as_deref() == Some(model);
    let model_id = model.to_owned();
    let form = display.server_url.as_ref().map(|input| input.entity_id());
    let row_focus = display
        .model_focus
        .get(index)
        .map(|(focus, _, _)| focus.clone());
    let name = crate::model_display::name(model);
    let button = Button::new(format!("provider-model-{index}"));
    let button = apply_action_variant(button, crate::components::ActionVariant::Ghost)
        .w_full()
        .small()
        .h(px(28.))
        .toggled(selected)
        .disabled(display.previewing)
        .accessibility_label(name.clone())
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .child(div().min_w_0().flex_1().truncate().child(name))
                .child(
                    div()
                        .size(px(crate::theme::INLINE_ICON_SIZE))
                        .when(selected, |slot| {
                            slot.child(
                                gpui_component::Icon::new(gpui_kit::assets::IconName::Check)
                                    .size(px(crate::theme::INLINE_ICON_SIZE)),
                            )
                        }),
                ),
        )
        .on_click(move |_, _, app| {
            weak.update(app, |view, cx| {
                let management = &mut view.provider_profiles.route_management;
                if management.flow.as_ref().is_some_and(|flow| {
                    !flow.previewing
                        && Some(flow.server_url.entity_id()) == form
                        && flow.model_focus.get(index).map(|(focus, _, _)| focus)
                            == row_focus.as_ref()
                }) && row_focus.is_some()
                {
                    management.select_model(model_id.clone(), cx);
                }
            })
            .ok();
        })
        .into_any_element();
    if let Some((focus, outer_was_focused, inner_was_focused)) = display.model_focus.get(index) {
        div()
            .on_prepaint(crate::components::reveal_focused(
                display.scroll.clone(),
                focus.clone(),
                outer_was_focused.clone(),
            ))
            .child(
                focus_reveal_region(display.model_scroll.clone(), focus, inner_was_focused)
                    .child(button),
            )
            .into_any_element()
    } else {
        button
    }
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
        ProviderRouteSetupKind::OpenAiCompatible => "Add OpenAI-compatible provider",
    }
}
