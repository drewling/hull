//! Empty Hull chat and its draft-only example prompts.

use super::command_suggestions::CommandSuggestionKeyAction;
use super::{SeatView, glide};
use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{Context, Focusable, Render, Window, div, prelude::*, px, svg};
use gpui_component::input::{Enter, Escape, MoveDown, MoveUp};
use gpui_component::{ElementExt as _, Icon};
use gpui_kit::TestSupportExt;
use gpui_kit::assets::IconName;

const WELCOME_TITLE_SIZE: f32 = 26.0;
const WELCOME_TITLE_LINE_HEIGHT: f32 = 31.0;
const WELCOME_HERO_GAP: f32 = 53.0;
const WELCOME_TITLE_COMPOSER_GAP: f32 = 55.0;

const WELCOME_TITLE: &str = "What do you want to achieve today?";
const WELCOME_MARK_SIZE: f32 = 64.0;
const EXAMPLE_MIN_WIDTH: f32 = 200.0;
const EXAMPLES: [(&str, &str, IconName); 3] = [
    (
        "Review priorities",
        "What needs my attention?",
        IconName::ListChecks,
    ),
    ("Project overview", "Summarise my projects", IconName::Files),
    ("Plan next steps", "Break down a task", IconName::Target),
];

pub(crate) fn welcome_column(first_run: bool, compact: bool, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    let title = if first_run {
        "Welcome to Hull"
    } else {
        WELCOME_TITLE
    };
    div()
        .w(px(CHAT_COLUMN_MAX_WIDTH))
        .max_w_full()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .when(!compact, |hero| {
                    hero.child(
                        svg()
                            .data(include_bytes!(
                                "../../../../assets/icon/Hull.icon/Assets/icon.svg"
                            ))
                            .size(px(WELCOME_MARK_SIZE))
                            .when(first_run, |mark| mark.mb(px(21.0)))
                            .when(!first_run, |mark| mark.mb(px(WELCOME_HERO_GAP)))
                            .text_color(theme.text),
                    )
                })
                .child(
                    div()
                        .id("hull-welcome-title")
                        .debug_selector(|| "hull-welcome-title".to_owned())
                        .role(gpui::Role::Heading)
                        .aria_label(title)
                        .text_size(px(WELCOME_TITLE_SIZE))
                        .line_height(px(WELCOME_TITLE_LINE_HEIGHT))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_center()
                        .when(first_run, |title| title.mb(px(7.0)))
                        .when(!first_run, |title| {
                            title.mb(px(if compact {
                                spacing::MD
                            } else {
                                WELCOME_TITLE_COMPOSER_GAP
                            }))
                        })
                        .child(title)
                        .test_support(),
                )
                .when(first_run, |column| {
                    column.child(
                        div()
                            .id("hull-first-run-subtitle")
                            .role(gpui::Role::Label)
                            .aria_label("Your AI team starts here.")
                            .text_size(px(crate::theme::BODY_SIZE))
                            .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .text_center()
                            .mb(px(if compact { spacing::MD } else { spacing::LG }))
                            .child("Your AI team starts here.")
                            .test_support(),
                    )
                }),
        )
}

pub(crate) fn welcome_scroll(
    content: gpui::Div,
    scroll: &gpui::ScrollHandle,
    compact_height: Option<gpui::Pixels>,
    window: &gpui::Window,
    cx: &gpui::App,
) -> impl IntoElement {
    let notice_reserve = if compact_height.is_some() {
        crate::toast_stack::ToastLayer::shelf_reserve(window, cx)
    } else {
        gpui::px(0.)
    };
    div()
        .id("hull-welcome-scroll")
        .debug_selector(|| "hull-welcome-scroll".to_owned())
        .track_scroll(scroll)
        .flex_1()
        .min_h_0()
        .w_full()
        .when_some(compact_height, |view, height| view.max_h(height))
        .overflow_y_scroll()
        .child(
            div()
                .min_h_full()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .when(compact_height.is_none(), |view| view.justify_center())
                .px(px(spacing::MD))
                .pb(px(spacing::MD))
                // A notice over a short window must not cover the heading.
                .pt(if notice_reserve > px(0.) {
                    notice_reserve + px(spacing::SM)
                } else {
                    px(spacing::MD)
                })
                .child(content),
        )
}

/// Records the top of the composer's box each frame.
fn composer_top_probe(top: std::rc::Rc<std::cell::Cell<Option<gpui::Pixels>>>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _, _| top.set(Some(bounds.top())),
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

impl SeatView {
    fn fill_welcome_prompt(&mut self, prompt: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.read(cx).value().is_empty() {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(prompt, window, cx);
            editor.set_selected_range(prompt.len()..prompt.len(), cx);
        });
        self.focus_composer(window, cx);
    }

    fn render_welcome(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let first_run = self.showing_open_folder(cx);
        let show_examples = self.loaded_project_count.is_some_and(|count| count > 0);
        let typing = !self.editor.read(cx).value().is_empty();
        let compact_height = crate::toast_stack::compact_shelf_viewport_height(window, cx);
        let top = self.welcome_composer_top.clone();
        let content = welcome_column(first_run, compact_height.is_some(), cx)
            .child(Self::with_command_suggestion_actions(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        self.glide_composer(
                            div()
                                .relative()
                                .w_full()
                                .child(self.composer_with_suggestions(true, window, cx))
                                .child(composer_top_probe(top)),
                            cx,
                        ),
                    )
                    .children(self.render_model_save_recovery(window, cx)),
                cx,
            ))
            .when(show_examples, |column| {
                column.child(self.render_welcome_examples(typing, window, cx))
            });
        welcome_scroll(content, &self.welcome_scroll, compact_height, window, cx)
    }

    /// The label and cards fade in when the welcome appears, as the composer glides back or projects
    /// finish loading, and out while the draft is not empty. They keep their space either way.
    fn render_welcome_examples(
        &self,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let shown = crate::components::enter_progress(
            "hull-welcome-examples",
            crate::components::DisclosureState::transition(!typing),
            window,
            cx,
        );
        div()
            .when(shown <= 0.0, |examples| examples.invisible())
            .opacity(shown)
            .w_full()
            .mt(px(spacing::LG))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .id("hull-welcome-examples-label")
                    .role(gpui::Role::Label)
                    .aria_label("Try asking")
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Try asking")
                    .test_support(),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(spacing::SM))
                    .children(
                        EXAMPLES
                            .into_iter()
                            .zip(&self.welcome_example_focus)
                            .enumerate()
                            .map(|(index, (example, focus))| {
                                self.render_welcome_example(
                                    index,
                                    example,
                                    (
                                        focus,
                                        focus.0.is_focused(window)
                                            && window.last_input_was_keyboard(),
                                    ),
                                    cx,
                                )
                            }),
                    ),
            )
    }

    fn render_welcome_example(
        &self,
        index: usize,
        (title, prompt, icon): (&'static str, &'static str, IconName),
        ((focus, was_focused), keyboard_focused): (
            &(gpui::FocusHandle, std::rc::Rc<std::cell::Cell<bool>>),
            bool,
        ),
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let icon = Icon::new(icon).text_color(theme.text_muted);
        let title_line = div()
            .text_size(px(crate::theme::BODY_SIZE))
            .line_height(px(spacing::MD))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(title);
        let prompt_line = div()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(prompt);
        let button = gpui_kit::base::Button::new(format!("hull-welcome-example-{index}"))
            .debug_selector(move || format!("hull-welcome-example-{index}"))
            .focusable(false)
            .tab_stop(false)
            .role(None)
            .flex()
            .items_center()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(spacing::COMPACT))
                    .child(icon.flex_shrink_0())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(spacing::ICON_GAP))
                            .child(title_line)
                            .child(prompt_line),
                    ),
            );
        crate::components::welcome_card(
            div().id(("hull-welcome-card", index)),
            theme,
            keyboard_focused,
        )
        .min_w(px(EXAMPLE_MIN_WIDTH))
        .role(gpui::Role::Button)
        .aria_label(format!("{title}: {prompt}"))
        .test_support()
        .track_focus(&focus.clone().tab_stop(true))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.fill_welcome_prompt(prompt, window, cx);
        }))
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if crate::components::is_plain_activation(event) {
                    this.fill_welcome_prompt(prompt, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }),
        )
        .on_prepaint(crate::components::reveal_focused(
            self.welcome_scroll.clone(),
            focus.clone(),
            was_focused.clone(),
        ))
        .child(button.w_full().h_full())
        .into_any_element()
    }
}

impl SeatView {
    /// The Hull chat has no header bar, so once it has a transcript that scrolls to the window's
    /// top edge. The shell leaves the title strip to it then.
    pub(crate) fn reaches_window_top(&self, cx: &gpui::App) -> bool {
        let transcript = self.transcript.read(cx);
        self.target.project.is_none()
            && (!transcript.is_empty_hull_chat() || transcript.is_find_open())
    }
}

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let transcript = self.transcript.read(cx);
        let welcome = transcript.is_empty_hull_chat() && !transcript.is_find_open();
        let initial_history_pending = transcript.is_initial_hull_history_pending();
        self.sync_composer(welcome, window, cx);
        if welcome != self.was_welcome {
            let from = if welcome {
                self.docked_composer_top.take()
            } else {
                self.welcome_composer_top.get()
            };
            self.composer_glide = from.filter(|_| !cx.reduce_motion()).map(|from| {
                self.glides += 1;
                (self.glides, from, Default::default())
            });
        }
        self.was_welcome = welcome;
        let chat = div()
            .key_context("SeatChat")
            .debug_selector(|| "seat-chat-pane".into())
            .on_action(
                cx.listener(|this, event: &gpui_component::input::Enter, window, cx| {
                    if !event.secondary
                        && !event.shift
                        && this.editor.read(cx).focus_handle(cx).is_focused(window)
                    {
                        cx.stop_propagation();
                    } else {
                        // Other focused controls, including the model picker, own their Enter.
                        cx.propagate();
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::keymap::FindInChat, window, cx| {
                    this.transcript
                        .update(cx, |transcript, cx| transcript.open_find(window, cx));
                }),
            )
            .size_full()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(cx.hull_theme().bg)
            .when(welcome, |view| view.child(self.render_welcome(window, cx)))
            .when(!welcome, |view| {
                view.child(self.render_header(window, cx))
                    .map(|view| match &self.team_tiles {
                        Some(tiles) => view.child(tiles.clone()),
                        None => view.child(self.transcript.clone()),
                    })
                    .children(self.render_queued_messages(cx))
                    .child(self.render_composer_area(initial_history_pending, window, cx))
            });
        // A project seat's header bar starts at the window's top, so a file beside it does too.
        let reaches_top = self.target.project.is_some() || self.reaches_window_top(cx);
        let panes = self
            .file_preview
            .update(cx, |preview, cx| {
                preview.render_split(chat.into_any_element(), reaches_top, window, cx)
            })
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // Before the focused composer sees Control-Return.
                if !event.is_held
                    && cx
                        .try_global::<crate::keymap::KeymapState>()
                        .is_some_and(|state| {
                            crate::keymap::matches_state(
                                event,
                                crate::keymap::ActionId::InterruptQueue,
                                state,
                            )
                        })
                    && this.interrupt_for_queue(cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let preview = this.file_preview.read(cx);
                if preview.is_open() && preview.viewer_replaces_host() {
                    return;
                }
                if cx
                    .try_global::<crate::keymap::KeymapState>()
                    .is_some_and(|state| {
                        crate::keymap::matches_state(
                            event,
                            crate::keymap::ActionId::FindInChat,
                            state,
                        )
                    })
                {
                    window.dispatch_action(Box::new(crate::keymap::FindInChat), cx);
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape")
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && this
                        .transcript
                        .update(cx, |transcript, cx| transcript.cancel_rewind(cx))
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape")
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && this
                        .transcript
                        .update(cx, |transcript, cx| transcript.close_find(window, cx))
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape")
                    && !event.is_held
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && this.stop_active_run(cx)
                {
                    cx.stop_propagation();
                }
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(panes)
            .children(self.render_terminal(window, cx))
    }
}

impl SeatView {
    fn with_command_suggestion_actions(container: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        container
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, _| {
                if event.keystroke.key.eq_ignore_ascii_case("enter") {
                    this.command_enter_pending = false;
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.editor.read(cx).focus_handle(cx).is_focused(window)
                    && this.handle_command_suggestion_action(
                        CommandSuggestionKeyAction::MoveUp,
                        window,
                        cx,
                    )
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.editor.read(cx).focus_handle(cx).is_focused(window)
                    && this.handle_command_suggestion_action(
                        CommandSuggestionKeyAction::MoveDown,
                        window,
                        cx,
                    )
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.editor.read(cx).focus_handle(cx).is_focused(window)
                    && this.handle_command_suggestion_action(
                        CommandSuggestionKeyAction::Escape,
                        window,
                        cx,
                    )
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if cfg!(windows)
                    && action.secondary
                    && !action.shift
                    && this.interrupt_for_queue(cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let selected = !this.command_enter_pending
                    && this.editor.read(cx).focus_handle(cx).is_focused(window)
                    && this.handle_command_suggestion_action(
                        CommandSuggestionKeyAction::Enter {
                            secondary: action.secondary,
                            shift: action.shift,
                        },
                        window,
                        cx,
                    );
                if this.command_enter_pending || selected {
                    this.command_enter_pending = true;
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
    }

    /// Names the recipient above the shared composer while the team chats are tiled.
    fn render_replying_to(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let progress = self.team_tiles.as_ref()?.read(cx).progress();
        let seat = self.seat()?;
        let theme = cx.hull_theme();
        let (path, tone) = crate::seat_symbol::seat_icon(seat.seat, seat.icon.as_deref());
        Some(
            div()
                .debug_selector(|| "seat-replying-to".into())
                // The row grows in and folds away with the grid, so the composer stays put.
                .when(progress < 1., |row| {
                    row.h(px(crate::theme::META_SIZE * 1.6 * progress))
                        .overflow_hidden()
                        .opacity(progress)
                })
                .w_full()
                .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                .flex()
                .items_center()
                .gap(px(spacing::ICON_GAP))
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child("Replying to")
                .child(
                    gpui::svg()
                        .path(path)
                        .flex_none()
                        .ml(px(spacing::XS))
                        .size(px(crate::theme::ICON_SIZE))
                        .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(seat.display_name.clone()),
                ),
        )
    }

    fn render_model_save_recovery(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let picker = self.model_picker.as_ref()?;
        let choice = picker.read(cx).dismissed_save_choice(window, cx)?;
        let picker = picker.downgrade();
        Some(
            div().w_full().max_w(px(CHAT_COLUMN_MAX_WIDTH)).child(
                crate::components::action_button(
                    "composer-model-save-content-retry",
                    crate::components::ActionVariant::Default,
                    crate::components::ActionSize::Small,
                )
                .label("Retry changing model")
                .on_click(move |_, window, cx| {
                    picker
                        .update(cx, |picker, cx| {
                            picker.retry_saved_choice(choice.clone(), window, cx)
                        })
                        .ok();
                }),
            ),
        )
    }

    fn composer_with_suggestions(
        &self,
        show: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let suggestions = show
            .then(|| self.render_command_suggestions(window, cx))
            .flatten();
        let menu_bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let positioned_bounds = menu_bounds.clone();
        let showing = suggestions.is_some();
        gpui_kit::base::Popup::new("seat-command-popup", self.composer.clone())
            .anchor(gpui::Anchor::BottomLeft)
            .offset(px(spacing::XS))
            .on_position(move |position, _| positioned_bounds.set(Some(position.bounds)))
            .w_full()
            .when(showing, |popup| {
                popup.on_mouse_down_out(cx.listener(
                    move |this, event: &gpui::MouseDownEvent, window, cx| {
                        if menu_bounds
                            .get()
                            .is_some_and(|bounds: gpui::Bounds<gpui::Pixels>| {
                                !bounds.contains(&event.position)
                            })
                        {
                            this.handle_command_suggestion_action(
                                CommandSuggestionKeyAction::Escape,
                                window,
                                cx,
                            );
                        }
                    },
                ))
            })
            .when_some(suggestions, |popup, panel| popup.content(panel))
    }

    /// Leaving the welcome with the first send glides the composer from where it sat to its
    /// docked place, and clearing the chat glides it back, on a short ease-out; every other time
    /// it is just there.
    fn glide_composer(&self, composer: gpui::Div, cx: &gpui::App) -> gpui::AnyElement {
        use gpui::AnimationExt as _;
        use gpui_component::ActiveTheme as _;

        let Some((generation, from, done)) = self
            .composer_glide
            .as_ref()
            .filter(|(.., done)| !done.get())
        else {
            return composer.into_any_element();
        };
        let (generation, from, done) = (*generation, *from, done.clone());
        let motion = cx.theme().motion_tokens();
        let easing = motion.easing_move.clone();
        glide::Glide::new(composer, from)
            .with_animation(
                gpui::ElementId::Name(format!("composer-glide-{generation}").into()),
                gpui::Animation::new(motion.duration_slow).with_easing(move |t| easing.sample(t)),
                move |glide, delta| {
                    done.set(delta >= 1.);
                    glide.progress(delta)
                },
            )
            .into_any_element()
    }

    /// The composer with its command suggestions above it, shared by every non-welcome layout.
    fn render_composer_area(
        &self,
        initial_history_pending: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let compact_menu = (window.viewport_size().height
            <= px(crate::shell::TITLEBAR_HEIGHT + crate::toast_stack::COMPACT_SHELF_MAX_HEIGHT))
        .then_some(self.model_picker.as_ref())
        .flatten()
        .and_then(|picker| {
            let picker = picker.read(cx);
            picker.open.then(|| picker.menu.borrow().clone()).flatten()
        });
        let menu_open = compact_menu.is_some();
        Self::with_command_suggestion_actions(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .min_h_0()
                .px(px(spacing::LG))
                .pt(px(spacing::SM))
                // FigCraft leaves 26 px under the composer's bottom edge.
                .pb(px(spacing::LG + spacing::XXXS))
                .gap(px(spacing::XS))
                .when_some(compact_menu, |area, menu| {
                    let menu_id = menu.entity_id();
                    area.child(
                        div()
                            .id("compact-model-menu-slot")
                            .w_full()
                            .max_w(px(720.))
                            .max_h(px(200.))
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                                let Some(picker) = &this.model_picker else {
                                    return;
                                };
                                let current = picker.read(cx).menu.borrow().clone();
                                let Some(menu) = current.filter(|menu| menu.entity_id() == menu_id)
                                else {
                                    return;
                                };
                                let focused = window.focused(cx);
                                let restore = menu.focus_handle(cx).contains_focused(window, cx);
                                picker.update(cx, |picker, cx| picker.set_open(false, cx));
                                if restore {
                                    let composer = this.composer.downgrade();
                                    let picker = picker.downgrade();
                                    let owner = cx.weak_entity();
                                    let shell = window
                                        .root::<gpui_kit::base::Root>()
                                        .flatten()
                                        .and_then(|root| {
                                            root.read(cx)
                                                .view()
                                                .clone()
                                                .downcast::<crate::shell::AppShell>()
                                                .ok()
                                        });
                                    let shell_focus = shell
                                        .as_ref()
                                        .map(|shell| shell.read(cx).focus_handle.clone());
                                    let shell = shell.map(|shell| shell.downgrade());
                                    window.on_next_frame(move |window, cx| {
                                        let current_focus = window.focused(cx);
                                        let mounted = owner.upgrade().is_some_and(|owner| {
                                            owner.read(cx).active
                                                && shell.as_ref().is_none_or(|shell| {
                                                    shell.upgrade().is_some_and(|shell| {
                                                        shell.read(cx).owns_active_conversation(
                                                            owner.entity_id(),
                                                            cx,
                                                        )
                                                    })
                                                })
                                        });
                                        if mounted
                                            && window.is_window_active()
                                            && (current_focus == focused
                                                || (shell_focus.is_some()
                                                    && current_focus == shell_focus))
                                            && picker
                                                .upgrade()
                                                .is_some_and(|picker| !picker.read(cx).open)
                                            && let Some(composer) = composer.upgrade()
                                        {
                                            composer.update(cx, |composer, cx| {
                                                composer.restore_model_focus(window, cx)
                                            });
                                        }
                                    });
                                }
                            }))
                            .child(menu),
                    )
                })
                .children(self.render_replying_to(cx))
                .child(
                    self.glide_composer(
                        div()
                            .w_full()
                            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                            .when(menu_open, |composer| composer.min_h_0().flex_shrink_1())
                            .when(!menu_open, |composer| composer.flex_shrink_0())
                            .relative()
                            .child(self.composer_with_suggestions(
                                !initial_history_pending,
                                window,
                                cx,
                            ))
                            .when(!initial_history_pending, |composer| {
                                // Only a settled chat can be cleared back to the welcome.
                                composer.child(composer_top_probe(self.docked_composer_top.clone()))
                            }),
                        cx,
                    ),
                )
                .children(
                    (!initial_history_pending)
                        .then(|| self.render_model_save_recovery(window, cx))
                        .flatten(),
                ),
            cx,
        )
    }
}
