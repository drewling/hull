use std::path::PathBuf;

use gpui::{App, Context, Entity, SharedString, Window, div, prelude::*, px, size, svg};
use gpui_component::{
    ActiveTheme as _,
    input::{Input, InputState},
};
use hull_desktop_shell::{BODY_SIZE, PAGE_TITLE_SIZE, ShellAssets, spacing};

struct DesktopPreview {
    input: Entity<InputState>,
    profile: SharedString,
}

impl DesktopPreview {
    fn new(profile: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Type here; input is not sent or saved.")
            }),
            profile,
        }
    }
}

impl gpui::Focusable for DesktopPreview {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(self.input.read(cx), cx)
    }
}

impl Render for DesktopPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(spacing::LG))
            .gap(px(spacing::MD))
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(BODY_SIZE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(svg().path("icons/list-todo.svg").size(px(spacing::LG)))
                    .child(
                        div()
                            .text_size(px(PAGE_TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Hull Desktop Preview"),
                    ),
            )
            .child("PREVIEW: native Windows window and input smoke test.")
            .child(format!("Scratch run: {}", self.profile))
            .child("This view shares Hull's native window geometry, embedded assets, font sizes and spacing. The diagnostic body is not the agent workspace.")
            .child("Runtime is not linked. Real projects, agent work, tools, process execution, permissions and provider sign-in are unavailable.")
            .child(Input::new(&self.input).cleanable(true))
            .child("Input stays in memory. Closing and reopening starts blank; no completed work or persisted profile is simulated.")
    }
}

pub(super) fn run(profile: PathBuf) {
    let Some(name) = profile.file_name() else {
        eprintln!("Hull Desktop Preview needs a named scratch run.");
        std::process::exit(2);
    };
    let label: SharedString = name.to_string_lossy().into_owned().into();
    gpui_kit::application()
        .with_assets(ShellAssets)
        .run(move |cx: &mut App| {
            cx.set_app_identity("com.hull.desktop.preview", "Hull Desktop Preview");
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let mut options = hull_desktop_shell::window_options(
                size(px(960.), px(640.)),
                true,
                cx,
            );
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some("Hull Desktop Preview".into());
                titlebar.appears_transparent = false;
                titlebar.traffic_light_position = None;
            }
            match gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_background_appearance(gpui::WindowBackgroundAppearance::Opaque);
                cx.new(|cx| DesktopPreview::new(label, window, cx))
            }) {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    eprintln!("Hull Desktop Preview could not open a native window: {error}");
                    std::process::exit(1);
                }
            }
        });
}
