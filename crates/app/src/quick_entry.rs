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
    ElementExt as _,
    input::{InputEvent, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use hull_core::{ProjectId, RunId};

use crate::{
    components::select_trigger,
    composer_pill::{Composer, ComposerEvent, ComposerStatus},
    dictation::Dictation,
    runtime_data::{PendingAttachment, RuntimeHostData},
    seat_view::{SeatViewTarget, attachment_prompt_options, read_attachments},
    shell::RuntimeHostGlobal,
    theme::{ActiveHullTheme as _, COMPOSER_RADIUS, LABEL_SIZE, META_SIZE, spacing},
};

mod hotkey;
#[cfg(windows)]
mod sendto;
#[cfg(target_os = "macos")]
mod service;
#[cfg(windows)]
#[path = "quick_entry/service/windows.rs"]
mod service;
#[cfg(windows)]
pub(crate) use sendto::{register as register_sendto, unregister as unregister_sendto};
#[cfg(test)]
mod tests;

actions!(quick_entry, [Dismiss]);

const PANEL_WIDTH: f32 = 600.0;
/// The panel's height before its first layout; it then fits its content.
const INITIAL_HEIGHT: f32 = 220.0;
const PICKER_WIDTH: f32 = 200.0;
/// Space the shared dropdown adds around its list: the gap under the trigger, the window margin,
/// and the menu's padding and border.
const PICKER_MENU_CLEARANCE: f32 = 6.0 + 8.0 + 2.0 * (4.0 + 1.0);
const QUOTE_MAX_HEIGHT: f32 = 120.0;

#[cfg(windows)]
use hull_cli::QuickEntryRequest;

/// What the Services menu handed over.
#[cfg(target_os = "macos")]
#[derive(Debug, Default, PartialEq)]
pub(crate) struct QuickEntryRequest {
    pub source_app: Option<String>,
    pub text: Option<String>,
    pub paths: Vec<PathBuf>,
}

/// The open Services panel.
#[derive(Default)]
struct QuickEntryState {
    window: Option<gpui::WindowHandle<gpui_kit::base::Root>>,
    entry: Option<Entity<QuickEntry>>,
}

impl gpui::Global for QuickEntryState {}

pub(crate) use hotkey::{
    HotkeyStatus, register as register_hotkey, suspend as suspend_hotkey, sync as sync_hotkey,
};

#[cfg(target_os = "macos")]
pub(crate) fn install(cx: &mut App) {
    install_service(cx);
}

#[cfg(windows)]
pub(crate) fn install_with_request(cx: &mut App, mut initial: Option<QuickEntryRequest>) {
    if initial.is_some() {
        service::remember_source();
    }
    install_service(cx);
    cx.observe_global::<RuntimeHostGlobal>(move |cx| {
        let host = &cx.global::<RuntimeHostGlobal>().0;
        if let Some(mut requests) = host.take_quick_entry_requests() {
            cx.spawn(async move |cx| {
                while let Some(intent) = requests.recv().await {
                    service::remember_source();
                    let shown = cx.update(|cx| open(intent.request.clone(), cx)).await;
                    intent.confirm(shown);
                }
            })
            .detach();
        }
        if let Some(request) = initial.take() {
            open(request, cx).detach();
        }
    })
    .detach();
}

fn install_service(cx: &mut App) {
    cx.set_global(QuickEntryState::default());
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some("QuickEntry"))]);
    // The Services channel holds requests during startup and while the preceding panel opens.
    let mut requests = Some(service::register());
    cx.observe_global::<RuntimeHostGlobal>(move |cx| {
        let Some(mut requests) = requests.take() else {
            return;
        };
        cx.spawn(async move |cx| {
            while let Some(request) = requests.recv().await {
                cx.update(|cx| open(request, cx)).await;
            }
        })
        .detach();
    })
    .detach();
}

fn open(request: QuickEntryRequest, cx: &mut App) -> Task<bool> {
    let host = cx.global::<RuntimeHostGlobal>().0.data();
    // A second request joins an open panel that holds a draft; otherwise it replaces the panel
    // rather than stacking another one.
    let request = match join_open_draft(request, false, cx) {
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
                return false;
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

/// The message the lead receives: each quoted selection above the user's request.
fn message_text(selections: &[Selection], request: &str) -> String {
    selections
        .iter()
        .map(|selection| format!("{}:\n\n{}\n\n", selection.label, selection.quote))
        .chain([request.to_owned()])
        .collect()
}

struct QuickEntry {
    data: RuntimeHostData,
    selections: Vec<Selection>,
    destinations: Vec<Destination>,
    destination: Destination,
    editor: Entity<TextareaState>,
    composer: Entity<Composer>,
    attachments: Vec<Arc<PendingAttachment>>,
    /// File reads in flight. Each adds its own result, so a later request never replaces one.
    reads: usize,
    /// The file picker is open, from launch until it returns a result or is cancelled.
    picking: bool,
    sending: Option<Task<()>>,
    /// Requests that arrived while sending. They are not part of that send: they open a fresh
    /// panel when it succeeds and join this draft when it fails.
    queued: Vec<QuickEntryRequest>,
    error: Option<String>,
    focus: FocusHandle,
    /// Where the picker's menu starts, so its height stops at the panel's bottom edge.
    menu_top: Pixels,
    _subscriptions: [Subscription; 2],
}

impl QuickEntry {
    fn new(
        data: RuntimeHostData,
        request: QuickEntryRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
                    secondary,
                    shift: false,
                } => entry.send(*secondary, cx),
                _ => {}
            }),
        ];
        let mut entry = Self {
            selections: Vec::new(),
            data,
            destinations: vec![Destination::hull_chat()],
            destination: Destination::hull_chat(),
            editor,
            composer,
            attachments: Vec::new(),
            reads: 0,
            picking: false,
            sending: None,
            queued: Vec::new(),
            error: None,
            focus: cx.focus_handle(),
            menu_top: px(0.),
            _subscriptions: subscriptions,
        };
        entry.load_projects(window, cx);
        entry.add_request(request, window, cx);
        entry
    }

    /// A later request: its selection is quoted after the earlier ones and its files join the
    /// attachments. While a send is in flight it waits instead, since that send closes the panel.
    fn add_request(
        &mut self,
        request: QuickEntryRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sending.is_some() {
            self.queued.push(request);
            return;
        }
        if let Some(text) = request.text.filter(|text| !text.trim().is_empty()) {
            let selection = Selection::new(request.source_app.as_deref(), &text);
            if !self
                .selections
                .iter()
                .any(|held| held.label == selection.label && held.quote == selection.quote)
            {
                self.selections.push(selection);
            }
        }
        self.read_files(request.paths, Vec::new(), window, cx);
        self.sync_composer(cx);
    }

    /// Something typed, attached or still arriving: a second request must join it.
    fn holds_draft(&self, cx: &App) -> bool {
        !self.editor.read(cx).value().trim().is_empty()
            || !self.attachments.is_empty()
            || self.inputs_pending()
            || self.sending.is_some()
    }

    /// Files are being chosen or read, so Send waits for them.
    fn inputs_pending(&self) -> bool {
        self.reads > 0 || self.picking
    }

    fn load_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |entry, cx| {
            let projects = crate::sidebar::load_consistent_project_window(&data).await;
            cx.update_window(window_handle, |_, _, cx| match projects {
                Ok(projects) => {
                    let items: Vec<Destination> = std::iter::once(Destination::hull_chat())
                        .chain(
                            projects
                                .into_iter()
                                .filter(|project| project.archived_at.is_none())
                                .map(|project| Destination {
                                    name: project.name.into(),
                                    project: Some(project.id),
                                }),
                        )
                        .collect();
                    entry
                        .update(cx, |entry, cx| {
                            // A destination picked while the list loaded stays selected.
                            entry.destination = items
                                .iter()
                                .find(|item| item.project == entry.destination.project)
                                .unwrap_or(&items[0])
                                .clone();
                            entry.destinations = items;
                            entry.sync_composer(cx);
                        })
                        .ok();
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

    fn destination_picker(
        &self,
        menu_max_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (destinations, current) = (self.destinations.clone(), self.destination.clone());
        let view = cx.weak_entity();
        select_trigger("quick-entry-destination", false, cx)
            .label(current.name.clone())
            .w(px(PICKER_WIDTH))
            .accessibility_label(format!("Send to: {}", current.name))
            .dropdown_menu(move |menu, _, _| {
                let menu = menu
                    .min_w(px(PICKER_WIDTH))
                    .max_h(menu_max_h)
                    .scrollable(true);
                destinations.iter().fold(menu, |menu, destination| {
                    let (view, picked) = (view.clone(), destination.clone());
                    menu.item(
                        PopupMenuItem::new(destination.name.clone())
                            .checked(destination.project == current.project)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |entry, cx| {
                                    let name = picked.project.map_or("Hull", |_| &picked.name);
                                    let placeholder = format!("Message {name}…");
                                    entry.editor.update(cx, |editor, cx| {
                                        editor.set_placeholder(placeholder, window, cx);
                                    });
                                    entry.destination = picked.clone();
                                    entry.sync_composer(cx);
                                })
                                .ok();
                            }),
                    )
                })
            })
    }

    /// Reads files off the UI thread and attaches them with any already-read pasted images.
    fn read_files(
        &mut self,
        paths: Vec<PathBuf>,
        results: Vec<Result<PendingAttachment, crate::seat_view::AttachmentFailure>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() && results.is_empty() {
            return;
        }
        let background = cx.background_executor().clone();
        let window_handle = window.window_handle();
        self.reads += 1;
        cx.spawn(async move |entry, cx| {
            let results = read_attachments(background, paths, results).await;
            cx.update_window(window_handle, |_, _, cx| {
                entry
                    .update(cx, |entry, cx| {
                        entry.reads -= 1;
                        let mut failures = Vec::new();
                        for result in results {
                            match result {
                                Ok(attachment) => entry.attachments.push(Arc::new(attachment)),
                                Err(failure) => failures.push(failure),
                            }
                        }
                        // A failed project load keeps its message when every file read fine.
                        if let Some(message) = crate::seat_view::failure_message(&failures) {
                            entry.error = Some(message);
                        }
                        entry.sync_composer(cx);
                    })
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    fn on_composer_event(
        &mut self,
        _: &Entity<Composer>,
        event: &ComposerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::Send => self.send(false, cx),
            ComposerEvent::AttachFile if !self.inputs_pending() && self.sending.is_none() => {
                let paths = cx.prompt_for_paths(attachment_prompt_options());
                let window_handle = window.window_handle();
                self.picking = true;
                self.sync_composer(cx);
                cx.spawn(async move |entry, cx| {
                    let picked = paths.await;
                    cx.update_window(window_handle, |_, window, cx| {
                        entry
                            .update(cx, |entry, cx| {
                                entry.picking = false;
                                // A cancelled or failed picker leaves the draft as it was.
                                if let Ok(Ok(Some(paths))) = picked {
                                    entry.read_files(paths, Vec::new(), window, cx);
                                }
                                entry.sync_composer(cx);
                            })
                            .ok();
                    })
                    .ok();
                })
                .detach();
            }
            ComposerEvent::Paste(item) if !self.inputs_pending() && self.sending.is_none() => {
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

    fn send(&mut self, alternate: bool, cx: &mut Context<Self>) {
        let steer_busy = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_none_or(|preferences| preferences.steer_busy_messages)
            ^ alternate;
        let request = self.editor.read(cx).value().trim().to_owned();
        let destination = self.destination.clone();
        if (request.is_empty() && self.attachments.is_empty())
            || self.inputs_pending()
            || self.sending.is_some()
        {
            return;
        }
        let text = message_text(&self.selections, &request);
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
                        data.send_seat_message(target, None, text, run, blocks, steer_busy)
                            .await
                    }
                    Some(project) => {
                        data.for_project(project, destination.name.to_string())
                            .send_to_lead(text, run, blocks, steer_busy)
                            .await
                    }
                },
            };
            entry
                .update(cx, |entry, cx| {
                    entry.sending = None;
                    let queued = std::mem::take(&mut entry.queued);
                    match result {
                        Ok(_) => cx.defer(move |cx| finish(queued, cx)),
                        Err(error) => {
                            entry.error = Some(error);
                            entry.sync_composer(cx);
                            // The failed send keeps its draft; the waiting requests join it.
                            cx.defer(move |cx| {
                                for request in queued {
                                    join_open_draft(request, false, cx).ok();
                                }
                            });
                        }
                    }
                })
                .ok();
        }));
        self.sync_composer(cx);
    }

    fn sync_composer(&mut self, cx: &mut Context<Self>) {
        let name = match &self.destination {
            Destination {
                name,
                project: Some(_),
            } => name.clone(),
            Destination { project: None, .. } => "Hull".into(),
        };
        let status = ComposerStatus {
            input_label: format!("Message {name}"),
            attachments: self.attachments.clone(),
            attachment_busy: self.inputs_pending(),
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

/// Hands the request to the open panel when it holds a draft, so a second Services request
/// cannot discard it. Returns the request when there is no draft to keep and `keep_empty` is off.
fn join_open_draft(
    request: QuickEntryRequest,
    keep_empty: bool,
    cx: &mut App,
) -> Result<(), QuickEntryRequest> {
    let state = cx.global::<QuickEntryState>();
    let (Some(window), Some(entry)) = (state.window, state.entry.clone()) else {
        return Err(request);
    };
    let mut request = Some(request);
    let joined = window.update(cx, |_, window, cx| {
        entry.update(cx, |entry, cx| {
            if !keep_empty && !entry.holds_draft(cx) {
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

/// Closes the panel and returns the user to the app they sent from, unless requests arrived
/// while it sent: those open a new panel, the first as its request and the rest joined to it.
fn finish(queued: Vec<QuickEntryRequest>, cx: &mut App) {
    dismiss(cx);
    let mut queued = queued.into_iter();
    let Some(first) = queued.next() else {
        service::return_to_source();
        return;
    };
    let opening = open(first, cx);
    cx.spawn(async move |cx| {
        opening.await;
        cx.update(|cx| {
            for request in queued {
                join_open_draft(request, true, cx).ok();
            }
        });
    })
    .detach();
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
            .child(
                div()
                    .child(self.destination_picker(menu_max_h, cx))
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
        let selections = self
            .selections
            .iter()
            .enumerate()
            .map(|(index, selection)| {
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
                            .id(("quick-entry-selection", index))
                            .max_h(px(QUOTE_MAX_HEIGHT))
                            .overflow_y_scroll()
                            .child(
                                gpui_kit::base::text::TextView::markdown(
                                    ("quick-entry-quote", index),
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
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.defer(|cx| finish(Vec::new(), cx))))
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
            .children(selections)
            .child(self.composer.clone())
            .children(
                self.composer
                    .read(cx)
                    .inline_messages(cx)
                    .into_iter()
                    .map(|message| {
                        // Below the composer so the draft stays readable; wraps so none of it is
                        // cut off. Each message is dismissed on its own, revealing the other.
                        let (id, role, border) = if message.error {
                            (
                                "quick-entry-error",
                                gpui::Role::Alert,
                                theme.status_error.opacity(0.30),
                            )
                        } else {
                            ("quick-entry-notice", gpui::Role::Status, theme.border)
                        };
                        let error = message.error;
                        gpui_component::h_flex()
                            .id(id)
                            .role(role)
                            .items_start()
                            .gap(px(spacing::SM))
                            .p(px(spacing::SM))
                            .rounded(px(spacing::XS))
                            .border_1()
                            .border_color(border)
                            .text_size(px(META_SIZE))
                            .child(div().flex_1().min_w_0().child(message.text))
                            .when(error, |row| {
                                row.child(
                                    crate::components::action_button(
                                        format!("{id}-dismiss"),
                                        crate::components::ActionVariant::Default,
                                        crate::components::ActionSize::Small,
                                    )
                                    .label("Dismiss")
                                    .accessibility_label("Dismiss")
                                    .on_click(cx.listener(
                                        move |entry, _, _, cx| {
                                            // Our own failure goes first; the dictation failure is
                                            // dismissed only when it is the one showing.
                                            if entry.error.take().is_none() {
                                                entry.composer.update(cx, |composer, cx| {
                                                    composer.dismiss_dictation_failure(cx);
                                                });
                                            }
                                            entry.sync_composer(cx);
                                        },
                                    )),
                                )
                            })
                    }),
            )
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
