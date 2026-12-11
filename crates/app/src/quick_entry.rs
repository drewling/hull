//! Quick entry: "Send to Hull" in the macOS Services menu opens a small composer over the app the
//! user is in, with the selected text or Finder files. Sending hands the request to the chosen
//! project's lead (or Hull) and closes the panel, so focus returns to that app.

use std::{path::PathBuf, sync::Arc};

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, Pixels,
    Render, SharedString, Subscription, Task, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, actions, canvas, div, prelude::*, px, size,
};
use gpui_component::{
    ElementExt as _, IndexPath, Sizable as _,
    input::{InputEvent, TextareaState},
    searchable_list::SearchableListItem,
    select::{Select, SelectEvent, SelectState},
};
use hull_cli::QuickEntryRequest;
use hull_core::{ProjectId, RunId};

use crate::{
    composer_pill::{Composer, ComposerEvent, ComposerStatus},
    dictation::Dictation,
    runtime_data::{PendingAttachment, RuntimeHostData},
    seat_view::{SeatViewTarget, attachment_prompt_options, read_attachments},
    shell::RuntimeHostGlobal,
    theme::{ActiveHullTheme as _, COMPOSER_RADIUS, LABEL_SIZE, META_SIZE, spacing},
};

#[cfg(target_os = "macos")]
mod hotkey;
#[cfg(target_os = "macos")]
mod service;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub(crate) use hotkey::{
    HotkeyStatus, register as register_hotkey, suspend as suspend_hotkey, sync as sync_hotkey,
};
#[cfg(windows)]
pub(crate) use windows::{HotkeyStatus, suspend_hotkey, sync_hotkey};

actions!(quick_entry, [Dismiss]);

const PANEL_WIDTH: f32 = 600.0;
/// The panel's height before its first layout; it then fits its content.
const INITIAL_HEIGHT: f32 = 220.0;
const PICKER_WIDTH: f32 = 200.0;
/// Space the shared dropdown adds around its list: the gap under the trigger, the window margin,
/// and the menu's padding and border.
const PICKER_MENU_CLEARANCE: f32 = 6.0 + 8.0 + 2.0 * (4.0 + 1.0);
const QUOTE_MAX_HEIGHT: f32 = 120.0;

/// The open panel and a request received before the runtime starts.
#[derive(Default)]
struct QuickEntryState {
    window: Option<gpui::WindowHandle<gpui_kit::base::Root>>,
    entry: Option<Entity<QuickEntry>>,
    pending: Option<QuickEntryRequest>,
}

impl gpui::Global for QuickEntryState {}

pub(crate) fn install(cx: &mut App, initial: Option<QuickEntryRequest>) {
    cx.set_global(QuickEntryState {
        pending: initial,
        ..Default::default()
    });
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some("QuickEntry"))]);
    cx.observe_global::<RuntimeHostGlobal>(|cx| {
        #[cfg(windows)]
        if let Some(host) = cx.try_global::<RuntimeHostGlobal>()
            && let Some(mut requests) = host.0.take_quick_entry_requests()
        {
            cx.spawn(async move |cx| {
                while let Some(intent) = requests.recv().await {
                    let shown = cx.update(|cx| open(intent.request.clone(), cx)).await;
                    intent.confirm(shown);
                }
            })
            .detach();
        }
        if let Some(request) = cx.global_mut::<QuickEntryState>().pending.take() {
            open(request, cx).detach();
        }
    })
    .detach();
    #[cfg(target_os = "macos")]
    {
        let mut requests = service::register();
        cx.spawn(async move |cx| {
            while let Some(request) = requests.recv().await {
                cx.update(|cx| open(request, cx)).await;
            }
        })
        .detach();
    }
}

fn open(request: QuickEntryRequest, cx: &mut App) -> Task<bool> {
    let Some(host) = cx
        .try_global::<RuntimeHostGlobal>()
        .map(|host| host.0.data())
    else {
        cx.global_mut::<QuickEntryState>().pending = Some(request);
        return Task::ready(false);
    };
    // Keep the user's draft when a second request arrives.
    let request = match join_open_draft(request, cx) {
        Ok(()) => return Task::ready(true),
        Err(request) => request,
    };
    dismiss(cx);
    let bounds = Bounds::centered(None, size(px(PANEL_WIDTH), px(INITIAL_HEIGHT)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        // A panel above every app and Space that leaves Hull's own windows where they are.
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| QuickEntry::new(host, request, window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok((window, entry)) => cx.update(|cx| {
            if let Err(error) = window.update(cx, |root, window, cx| {
                if let Ok(root) = root.downcast::<gpui_kit::base::Root>() {
                    root.update(cx, |root, cx| {
                        root.style().background = Some(gpui::transparent_black().into());
                        cx.notify();
                    });
                }
                window.activate_window();
            }) {
                tracing::warn!(%error, "quick entry closed before it was shown");
            }
            let state = cx.global_mut::<QuickEntryState>();
            state.window = window.downcast();
            state.entry = Some(entry);
            true
        }),
        Err(error) => {
            tracing::error!(%error, "failed to open quick entry");
            false
        }
    })
}
#[derive(Clone, Debug, PartialEq)]
struct Destination {
    name: SharedString,
    /// `None` is Hull chat.
    project: Option<ProjectId>,
}

impl Destination {
    /// Named apart from projects, one of which may well be called Hull.
    fn hull_chat() -> Self {
        Self {
            name: "Hull chat".into(),
            project: None,
        }
    }
}

impl SearchableListItem for Destination {
    type Value = Self;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &Self::Value {
        self
    }
}

/// Selected text, quoted for the lead, and where it came from.
struct Selection {
    label: SharedString,
    quote: SharedString,
}

impl Selection {
    fn new(source_app: Option<&str>, text: &str) -> Self {
        Self {
            label: source_app.map_or_else(
                || "Selected text".into(),
                |app| format!("Selected text from {app}").into(),
            ),
            quote: text
                .trim()
                .lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n")
                .into(),
        }
    }
}

/// The message the lead receives: the quoted selection above the user's request.
fn message_text(selection: Option<&Selection>, request: &str) -> String {
    match selection {
        Some(selection) => format!("{}:\n\n{}\n\n{request}", selection.label, selection.quote),
        None => request.to_owned(),
    }
}

struct QuickEntry {
    data: RuntimeHostData,
    selection: Option<Selection>,
    destinations: Entity<SelectState<Vec<Destination>>>,
    editor: Entity<TextareaState>,
    composer: Entity<Composer>,
    attachments: Vec<Arc<PendingAttachment>>,
    reading: Option<Task<()>>,
    sending: Option<Task<()>>,
    error: Option<String>,
    focus: FocusHandle,
    /// Where the picker's menu starts, so its height stops at the panel's bottom edge.
    menu_top: Pixels,
    _subscriptions: [Subscription; 3],
}

impl QuickEntry {
    fn new(
        data: RuntimeHostData,
        request: QuickEntryRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let destinations = cx.new(|cx| {
            SelectState::new(
                vec![Destination::hull_chat()],
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Message Hull…")
                .submit_on_enter(true)
        });
        let dictation = cx.new(|cx| Dictation::new(editor.clone(), &data, window, cx));
        let composer = cx.new(|cx| {
            Composer::new(
                crate::seat_view::composer_config(false),
                editor.clone(),
                Some(dictation),
                cx,
            )
        });
        editor.read(cx).focus_handle(cx).focus(window, cx);
        let subscriptions = [
            cx.subscribe_in(&composer, window, Self::on_composer_event),
            cx.subscribe(&editor, |entry, _, event, cx| match event {
                InputEvent::Change => {
                    if let Some(dictation) = entry.composer.read(cx).dictation().cloned() {
                        dictation.update(cx, |dictation, cx| dictation.editor_changed(cx));
                    }
                    entry.error = None;
                    entry.sync_composer(cx);
                }
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } => entry.send(cx),
                _ => {}
            }),
            cx.subscribe(&destinations, |entry, _, _: &SelectEvent<_>, cx| {
                entry.sync_composer(cx);
            }),
        ];
        let mut entry = Self {
            selection: request
                .text
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .map(|text| Selection::new(request.source_app.as_deref(), text)),
            data,
            destinations,
            editor,
            composer,
            attachments: Vec::new(),
            reading: None,
            sending: None,
            error: None,
            focus: cx.focus_handle(),
            menu_top: px(0.),
            _subscriptions: subscriptions,
        };
        entry.load_projects(window, cx);
        entry.read_files(request.paths, Vec::new(), window, cx);
        entry.sync_composer(cx);
        entry
    }

    /// A later request: its selection replaces the quote and its files join the attachments.
    fn add_request(
        &mut self,
        request: QuickEntryRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = request.text.filter(|text| !text.trim().is_empty()) {
            self.selection = Some(Selection::new(request.source_app.as_deref(), &text));
        }
        self.read_files(request.paths, Vec::new(), window, cx);
        self.sync_composer(cx);
    }

    fn destination(&self, cx: &App) -> Option<Destination> {
        self.destinations.read(cx).selected_value().cloned()
    }

    fn load_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let destinations = self.destinations.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |entry, cx| {
            let page = data
                .load_projects(0, crate::sidebar::PROJECT_PAGE_SIZE)
                .await;
            cx.update_window(window_handle, |_, window, cx| match page {
                Ok(page) => {
                    let items = std::iter::once(Destination::hull_chat())
                        .chain(
                            page.projects
                                .into_iter()
                                .filter(|project| project.archived_at.is_none())
                                .map(|project| Destination {
                                    name: project.name.into(),
                                    project: Some(project.id),
                                }),
                        )
                        .collect();
                    destinations.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        select.set_selected_index(Some(IndexPath::default()), window, cx);
                    });
                }
                Err(error) => {
                    entry
                        .update(cx, |entry, cx| {
                            entry.error = Some(format!(
                                "Couldn’t load projects, so only Hull is listed: {error}"
                            ));
                            entry.sync_composer(cx);
                        })
                        .ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads files off the UI thread and attaches them with any already-read pasted images.
    fn read_files(
        &mut self,
        paths: Vec<PathBuf>,
        results: Vec<Result<PendingAttachment, crate::seat_view::AttachmentError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() && results.is_empty() {
            return;
        }
        let background = cx.background_executor().clone();
        let window_handle = window.window_handle();
        self.reading = Some(cx.spawn(async move |entry, cx| {
            let results = read_attachments(background, paths, results).await;
            cx.update_window(window_handle, |_, _, cx| {
                entry
                    .update(cx, |entry, cx| {
                        entry.reading = None;
                        let mut failure = None;
                        for result in results {
                            match result {
                                Ok(attachment) => entry.attachments.push(Arc::new(attachment)),
                                Err(error) => failure = failure.or(Some(error.message())),
                            }
                        }
                        // A failed project load keeps its message when every file read fine.
                        if let Some(failure) = failure {
                            entry.error = Some(failure.to_owned());
                        }
                        entry.sync_composer(cx);
                    })
                    .ok();
            })
            .ok();
        }));
    }

    fn on_composer_event(
        &mut self,
        _: &Entity<Composer>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Send => self.send(cx),
            ComposerEvent::AttachFile if self.reading.is_none() => {
                let paths = cx.prompt_for_paths(attachment_prompt_options());
                let window_handle = window.window_handle();
                cx.spawn(async move |entry, cx| {
                    // A cancelled or failed picker leaves the draft as it was.
                    let Ok(Ok(Some(paths))) = paths.await else {
                        return;
                    };
                    cx.update_window(window_handle, |_, window, cx| {
                        entry
                            .update(cx, |entry, cx| {
                                entry.read_files(paths, Vec::new(), window, cx)
                            })
                            .ok();
                    })
                    .ok();
                })
                .detach();
            }
            ComposerEvent::Paste(item) if self.reading.is_none() => {
                let (images, paths) = crate::seat_view::pasted_attachments(item);
                self.read_files(paths, images, window, cx);
            }
            ComposerEvent::RemoveAttachment(attachment) => {
                self.attachments
                    .retain(|attached| !Arc::ptr_eq(attached, attachment));
                self.sync_composer(cx);
            }
            _ => {}
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let request = self.editor.read(cx).value().trim().to_owned();
        let Some(destination) = self.destination(cx) else {
            return;
        };
        if (request.is_empty() && self.attachments.is_empty())
            || self.reading.is_some()
            || self.sending.is_some()
        {
            return;
        }
        let text = message_text(self.selection.as_ref(), &request);
        let attachments = self.attachments.clone();
        let data = self.data.clone();
        self.error = None;
        self.sending = Some(cx.spawn(async move |entry, cx| {
            let run = RunId::new();
            let result = match data.attachment_blocks(&attachments).await {
                Err(error) => Err(error),
                Ok(blocks) => match destination.project {
                    None => {
                        let target = SeatViewTarget {
                            project: None,
                            seat: data.hull_seat_id(),
                        };
                        data.send_seat_message(target, None, text, run, blocks)
                            .await
                    }
                    Some(project) => {
                        data.for_project(project, destination.name.to_string())
                            .send_to_lead(text, run, blocks)
                            .await
                    }
                },
            };
            entry
                .update(cx, |entry, cx| {
                    entry.sending = None;
                    match result {
                        Ok(_) => cx.defer(finish),
                        Err(error) => {
                            entry.error = Some(error);
                            entry.sync_composer(cx);
                        }
                    }
                })
                .ok();
        }));
        self.sync_composer(cx);
    }

    fn sync_composer(&mut self, cx: &mut Context<Self>) {
        let name = match self.destination(cx) {
            Some(Destination {
                name,
                project: Some(_),
            }) => name,
            _ => "Hull".into(),
        };
        let status = ComposerStatus {
            input_label: format!("Message {name}"),
            attachments: self.attachments.clone(),
            attachment_busy: self.reading.is_some(),
            inline_messages: true,
            error: self.error.clone(),
            sending: self.sending.is_some(),
            editor_disabled: self.sending.is_some(),
            ..ComposerStatus::default()
        };
        self.composer
            .update(cx, |composer, cx| composer.set_status(status, cx));
        cx.notify();
    }
}

/// Hands the request to the open panel when it holds something typed or attached, so a second
/// Services request cannot discard it. Returns the request when there is no draft to keep.
fn join_open_draft(request: QuickEntryRequest, cx: &mut App) -> Result<(), QuickEntryRequest> {
    let state = cx.global::<QuickEntryState>();
    let (Some(window), Some(entry)) = (state.window, state.entry.clone()) else {
        return Err(request);
    };
    let mut request = Some(request);
    let joined = window.update(cx, |_, window, cx| {
        entry.update(cx, |entry, cx| {
            if entry.editor.read(cx).value().trim().is_empty() && entry.attachments.is_empty() {
                return;
            }
            if let Some(request) = request.take() {
                entry.add_request(request, window, cx);
            }
            window.activate_window();
        })
    });
    match (joined, request) {
        (Ok(()), None) => Ok(()),
        (_, Some(request)) => Err(request),
        (Err(_), None) => Ok(()),
    }
}

/// Closes the panel.
fn dismiss(cx: &mut App) {
    cx.global_mut::<QuickEntryState>().entry = None;
    if let Some(window) = cx.global_mut::<QuickEntryState>().window.take() {
        window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// Closes the panel and returns the user to the app they sent from.
fn finish(cx: &mut App) {
    dismiss(cx);
    #[cfg(target_os = "macos")]
    service::return_to_source();
}

impl Focusable for QuickEntry {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for QuickEntry {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        // The panel window clips anything past its edge, so the menu scrolls inside it instead.
        let menu_max_h = (window.viewport_size().height - self.menu_top).max(px(0.));
        let entity = cx.entity();
        let header = div()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Send to"),
            )
            // Size the box around the Select: it sizes and aligns its menu to that box.
            .child(
                div()
                    .w(px(PICKER_WIDTH))
                    .child(
                        Select::new(&self.destinations)
                            .id("quick-entry-destination")
                            .accessibility_label("Send to")
                            .small()
                            .menu_max_h(menu_max_h),
                    )
                    .on_prepaint(move |bounds, _, cx| {
                        let top = bounds.bottom() + px(PICKER_MENU_CLEARANCE);
                        entity.update(cx, |entry, cx| {
                            if entry.menu_top != top {
                                entry.menu_top = top;
                                cx.notify();
                            }
                        });
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .text_right()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_faint)
                    .child("Esc to close"),
            );
        let selection = self.selection.as_ref().map(|selection| {
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .child(
                    div()
                        .text_size(px(LABEL_SIZE))
                        .text_color(theme.text_muted)
                        .child(selection.label.clone()),
                )
                .child(
                    div()
                        .id("quick-entry-selection")
                        .max_h(px(QUOTE_MAX_HEIGHT))
                        .overflow_y_scroll()
                        .child(
                            gpui_kit::base::text::TextView::markdown(
                                "quick-entry-quote",
                                selection.quote.clone(),
                            )
                            .image_source(crate::transcript::links::suppress_image)
                            .selectable(true)
                            .text_color(theme.text_muted),
                        ),
                )
        });
        let panel_width = px(PANEL_WIDTH);
        div()
            .id("quick-entry")
            .key_context("QuickEntry")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.defer(finish)))
            .relative()
            .w(panel_width)
            .flex()
            .flex_col()
            .gap(px(spacing::COMPACT))
            .p(px(spacing::SM))
            .bg(theme.raised)
            .border_1()
            .border_color(theme.border)
            .rounded(px(COMPOSER_RADIUS))
            .text_color(theme.text)
            .child(header)
            .children(selection)
            .child(self.composer.clone())
            .children(self.composer.read(cx).inline_error(cx).map(|message| {
                // Below the composer so the draft stays readable; wraps so none of it is cut off.
                gpui_component::h_flex()
                    .id("quick-entry-notice")
                    .role(gpui::Role::Alert)
                    .items_start()
                    .gap(px(spacing::SM))
                    .p(px(spacing::SM))
                    .rounded(px(spacing::XS))
                    .border_1()
                    .border_color(theme.status_error.opacity(0.30))
                    .text_size(px(META_SIZE))
                    .child(div().flex_1().min_w_0().child(message))
                    .child(
                        crate::components::action_button(
                            "quick-entry-notice-dismiss",
                            crate::components::ActionVariant::Quiet,
                            crate::components::ActionSize::Small,
                        )
                        .label("Dismiss")
                        .accessibility_label("Dismiss")
                        .on_click(cx.listener(|entry, _, _, cx| {
                            entry.error = None;
                            entry
                                .composer
                                .update(cx, |composer, cx| composer.dismiss_dictation_error(cx));
                            entry.sync_composer(cx);
                        })),
                    )
            }))
            // The window fits the panel once it is laid out; the quote scrolls past its cap.
            .child(
                canvas(
                    move |bounds, window, _| {
                        let height = bounds.size.height;
                        if (window.viewport_size().height - height).abs() > px(0.5) {
                            window.resize(size(panel_width, height));
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }
}
