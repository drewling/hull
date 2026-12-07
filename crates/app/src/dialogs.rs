//! Dialogs whose opener must later close that dialog and no other.

use std::{
    collections::HashMap,
    rc::{Rc, Weak},
};

use gpui::{App, FocusHandle, Global, Styled as _, Window, WindowId, px};

use crate::components::DIALOG_INSET;
use gpui_component::{
    WindowExt as _,
    dialog::{AlertDialog, Dialog, DialogEntrance},
};

/// Per window, the dialogs opened here from oldest to newest. A dialog is gone
/// once the root drops its builder, which owns the paired guard.
#[derive(Default)]
struct OpenDialogs(HashMap<WindowId, Vec<(FocusHandle, Weak<()>)>>);

impl Global for OpenDialogs {}

pub(crate) trait WindowDialogExt {
    /// Opens a dialog and returns its owner handle.
    fn open_owned_dialog<F>(&mut self, cx: &mut App, build: F) -> FocusHandle
    where
        F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static;

    /// Opens an alert dialog and returns its owner handle.
    fn open_owned_alert_dialog<F>(&mut self, cx: &mut App, build: F) -> FocusHandle
    where
        F: Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static;

    /// Closes the dialog `owner` opened. Does nothing when that dialog is
    /// already gone, and while a newer dialog is open above it: the root can
    /// only close the newest dialog.
    fn close_owned_dialog(&mut self, owner: &FocusHandle, cx: &mut App);

    /// Like `close_owned_dialog`, then runs `then` after the exit, where callers clear the state
    /// the dialog's builder reads. Runs at once when nothing closes.
    fn close_owned_dialog_then(
        &mut self,
        owner: &FocusHandle,
        cx: &mut App,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
    );
}

impl WindowDialogExt for Window {
    fn open_owned_dialog<F>(&mut self, cx: &mut App, build: F) -> FocusHandle
    where
        F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    {
        let guard = Rc::new(());
        let alive = Rc::downgrade(&guard);
        self.open_dialog(cx, move |dialog, window, app| {
            let _guard = &guard;
            build(
                dialog
                    .centered()
                    .entrance(DialogEntrance::FadeSlide)
                    .px(px(DIALOG_INSET))
                    .pt(px(23.))
                    .pb_0(),
                window,
                app,
            )
        });
        register_opened_dialog(self, alive, cx)
    }

    fn open_owned_alert_dialog<F>(&mut self, cx: &mut App, build: F) -> FocusHandle
    where
        F: Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static,
    {
        let guard = Rc::new(());
        let alive = Rc::downgrade(&guard);
        self.open_alert_dialog(cx, move |alert, window, app| {
            let _guard = &guard;
            build(
                alert.centered().entrance(DialogEntrance::FadeSlide),
                window,
                app,
            )
        });
        register_opened_dialog(self, alive, cx)
    }

    fn close_owned_dialog(&mut self, owner: &FocusHandle, cx: &mut App) {
        let window_id = self.window_handle().window_id();
        let stack = cx
            .default_global::<OpenDialogs>()
            .0
            .entry(window_id)
            .or_default();
        stack.retain(|(_, alive)| alive.strong_count() > 0);
        if stack.last().is_some_and(|(newest, _)| newest == owner) {
            stack.pop();
            self.close_dialog(cx);
        }
    }

    fn close_owned_dialog_then(
        &mut self,
        owner: &FocusHandle,
        cx: &mut App,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let window_id = self.window_handle().window_id();
        let stack = cx
            .default_global::<OpenDialogs>()
            .0
            .entry(window_id)
            .or_default();
        stack.retain(|(_, alive)| alive.strong_count() > 0);
        if stack.last().is_some_and(|(newest, _)| newest == owner) {
            stack.pop();
            self.close_dialog_then(cx, then);
        } else {
            then(self, cx);
        }
    }
}

/// Records the dialog the root just opened and focused as the newest one.
fn register_opened_dialog(window: &mut Window, alive: Weak<()>, cx: &mut App) -> FocusHandle {
    // The root focuses a newly opened dialog before this runs.
    let owner = window.focused(cx).unwrap_or_else(|| cx.focus_handle());
    let window_id = window.window_handle().window_id();
    let stack = cx
        .default_global::<OpenDialogs>()
        .0
        .entry(window_id)
        .or_default();
    stack.retain(|(_, alive)| alive.strong_count() > 0);
    stack.push((owner.clone(), alive));
    owner
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, IntoElement, Render, div};

    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui::test]
    fn an_owner_closes_only_its_own_dialog(cx: &mut gpui::TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let lower = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Lower"));
            window.draw(cx).clear(cx);
            let upper = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Upper"));
            window.draw(cx).clear(cx);

            window.close_owned_dialog(&lower, cx);
            assert!(window.has_active_dialog(cx), "the lower dialog is covered");

            window.close_owned_dialog(&upper, cx);
            window.draw(cx).clear(cx);
            window.close_owned_dialog(&upper, cx);
            assert!(
                window.has_active_dialog(cx),
                "a stale owner must not close the dialog beneath it"
            );

            window.close_owned_dialog(&lower, cx);
            assert!(!window.has_active_dialog(cx));
        });
    }

    /// Samples the dialog surface every 16ms of the test clock: it enters on a spring that
    /// never overshoots, settles quickly, and leaves faster than it came.
    #[gpui::test]
    fn dialog_enters_smoothly_and_leaves_faster(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let frame = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| window.draw(cx).clear(cx));
            window.debug_bounds("dialog-0").map(|bounds| bounds.top())
        };
        let step = std::time::Duration::from_millis(16);
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| dialog.title("Motion"));
        });
        let mut tops = vec![frame(window).expect("dialog is painted")];
        let mut entered = 0;
        while entered < 40 {
            window.executor().advance_clock(step);
            tops.push(frame(window).expect("dialog stays painted"));
            entered += 1;
            if tops.len() > 4
                && tops[tops.len() - 4..]
                    .iter()
                    .all(|top| *top == tops[tops.len() - 1])
            {
                break;
            }
        }
        let rest = *tops.last().expect("sampled");
        assert!(
            tops.windows(2).all(|pair| pair[0] <= pair[1]),
            "no overshoot: {tops:?}"
        );
        assert!(tops[0] < rest, "starts displaced: {tops:?}");
        let enter_ms = (entered - 3) * 16;
        assert!(
            (100..=450).contains(&enter_ms),
            "enter took {enter_ms}ms: {tops:?}"
        );

        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        frame(window);
        window.update(|window, cx| window.close_dialog(cx));
        let mut exited = 0;
        while frame(window).is_some() && exited < 40 {
            window.executor().advance_clock(step);
            exited += 1;
        }
        let exit_ms = exited * 16;
        assert!((100..=220).contains(&exit_ms), "exit took {exit_ms}ms");
        eprintln!("dialog enter {enter_ms}ms exit {exit_ms}ms");
    }

    /// With Reduce Motion on and the crossfade enabled, a dialog fades out over about 120ms
    /// instead of vanishing in one frame.
    #[gpui::test]
    fn reduced_motion_dialogs_crossfade(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(true);
            cx.set_global(gpui_component::dialog::DialogCrossfade);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let painted = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| window.draw(cx).clear(cx));
            window.debug_bounds("dialog-0").is_some()
        };
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| dialog.title("Reduced"));
        });
        assert!(painted(window));
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(200));
        assert!(painted(window));
        window.update(|window, cx| window.close_dialog(cx));
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(16));
        assert!(painted(window), "still fading after one frame");
        window
            .executor()
            .advance_clock(std::time::Duration::from_millis(130));
        assert!(!painted(window), "gone once the crossfade ends");
    }

    /// A builder that reads state its own `on_close` clears, like the MCP editor, keeps its
    /// content through the exit instead of collapsing to an empty box.
    #[gpui::test]
    fn dialog_content_survives_on_close_clearing_its_state(cx: &mut gpui::TestAppContext) {
        use gpui::ParentElement as _;
        use std::{cell::Cell, rc::Rc, time::Duration};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let open = Rc::new(Cell::new(true));
        let state = open.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                if !state.get() {
                    return dialog;
                }
                let state = state.clone();
                dialog
                    .title("Draft")
                    .child(div().h(px(200.)))
                    .on_close(move |_, _, _| state.set(false))
            });
        });
        let height = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| window.draw(cx).clear(cx));
            window
                .debug_bounds("dialog-0")
                .map(|bounds| bounds.size.height)
        };
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        let full = height(window).expect("dialog is painted");
        window.simulate_keystrokes("escape");
        for _ in 0..8 {
            window.executor().advance_clock(Duration::from_millis(16));
            if let Some(now) = height(window) {
                assert_eq!(
                    now, full,
                    "content must not collapse while the dialog leaves"
                );
            }
        }
        window.executor().advance_clock(Duration::from_millis(100));
        window.run_until_parked();
        assert!(height(window).is_none(), "dialog is gone after its exit");
        assert!(!open.get(), "on_close ran once the exit finished");
    }
    #[gpui::test]
    fn reopening_during_the_exit_drops_the_stale_on_close(cx: &mut gpui::TestAppContext) {
        use std::{cell::Cell, rc::Rc, time::Duration};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let closes = Rc::new(Cell::new(0));
        let open = |window: &mut gpui::VisualTestContext, closes: &Rc<Cell<u32>>| {
            let closes = closes.clone();
            window.update(|window, cx| {
                window.open_dialog(cx, move |dialog, _, _| {
                    let closes = closes.clone();
                    dialog
                        .title("Draft")
                        .on_close(move |_, _, _| closes.set(closes.get() + 1))
                });
            });
        };
        open(window, &closes);
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("escape");
        window.executor().advance_clock(Duration::from_millis(16));
        open(window, &closes);
        window.executor().advance_clock(Duration::from_millis(400));
        window.run_until_parked();
        assert_eq!(closes.get(), 0, "the reopened dialog keeps its state");
    }
    #[gpui::test]
    fn programmatic_close_keeps_content_until_the_state_is_cleared(cx: &mut gpui::TestAppContext) {
        use gpui::ParentElement as _;
        use gpui_component::WindowExt as _;
        use std::{cell::Cell, rc::Rc, time::Duration};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let draft = Rc::new(Cell::new(true));
        let state = draft.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                if !state.get() {
                    return dialog;
                }
                dialog.title("Draft").child(div().h(px(200.)))
            });
        });
        let height = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| window.draw(cx).clear(cx));
            window
                .debug_bounds("dialog-0")
                .map(|bounds| bounds.size.height)
        };
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        let full = height(window).expect("dialog is painted");
        let cleared = draft.clone();
        window.update(|window, cx| window.close_dialog_then(cx, move |_, _| cleared.set(false)));
        for _ in 0..8 {
            window.executor().advance_clock(Duration::from_millis(16));
            if let Some(now) = height(window) {
                assert_eq!(now, full, "content stays while the dialog leaves");
            }
        }
        window.executor().advance_clock(Duration::from_millis(100));
        window.run_until_parked();
        assert!(height(window).is_none(), "dialog is gone after its exit");
        assert!(!draft.get(), "state was cleared after the exit");
    }
    #[gpui::test]
    fn enter_activates_the_focused_dialog_button(cx: &mut gpui::TestAppContext) {
        use gpui::{KeyDownEvent, KeyUpEvent, ParentElement as _};
        use std::{cell::Cell, rc::Rc};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let clicks = Rc::new(Cell::new(0));
        let count = clicks.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, cx| {
                let count = count.clone();
                dialog
                    .title("Add")
                    .child(div().h(px(40.)))
                    .footer(
                        crate::components::dialog_footer(cx).child(
                            crate::components::action_button(
                                "save",
                                crate::components::ActionVariant::Primary,
                                crate::components::ActionSize::Default,
                            )
                            .label("Save")
                            .on_click(move |_, _, _| count.set(count.get() + 1)),
                        ),
                    )
                    .on_ok(|_, _, _| false)
            });
        });
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        let focused = |window: &mut gpui::VisualTestContext| {
            window.update(|window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Save") && item.focused() == Some(true))
            })
        };
        for _ in 0..8 {
            if focused(window) {
                break;
            }
            window.update(|window, cx| {
                window.focus_next(cx);
                window.draw(cx).clear(cx);
            });
        }
        assert!(focused(window), "Save is keyboard focusable");
        let keystroke = crate::keymap::parse_chord("enter").unwrap();
        window.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(KeyUpEvent { keystroke });
        assert_eq!(clicks.get(), 1, "Enter activates the focused button once");
    }
    #[gpui::test]
    fn enter_with_no_button_focused_runs_the_default_action(cx: &mut gpui::TestAppContext) {
        use gpui::ParentElement as _;
        use std::{cell::Cell, rc::Rc};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let confirmed = Rc::new(Cell::new(0));
        let count = confirmed.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                let count = count.clone();
                dialog
                    .title("Rename")
                    .child(div().h(px(40.)))
                    .on_ok(move |_, _, _| {
                        count.set(count.get() + 1);
                        true
                    })
            });
        });
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("enter");
        assert_eq!(
            confirmed.get(),
            1,
            "Return confirms the dialog's default action"
        );
    }
    #[gpui::test]
    fn owned_close_clears_state_after_the_exit_and_only_for_the_newest_dialog(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::WindowDialogExt as _;
        use gpui::ParentElement as _;
        use std::{cell::Cell, rc::Rc, time::Duration};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let shown = Rc::new(Cell::new(true));
        let state = shown.clone();
        let owner = window.update(|window, cx| {
            window.open_owned_dialog(cx, move |dialog, _, _| {
                if !state.get() {
                    return dialog;
                }
                dialog.title("Owned").child(div().h(px(120.)))
            })
        });
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let cleared = shown.clone();
        window.update(|window, cx| {
            window.close_owned_dialog_then(&owner, cx, move |_, _| cleared.set(false));
        });
        assert!(shown.get(), "state is still set while the dialog leaves");
        window.executor().advance_clock(Duration::from_millis(300));
        window.run_until_parked();
        assert!(!shown.get(), "state is cleared after the exit");
    }
    fn return_in_text_input_runs_default_action(
        cx: &mut gpui::TestAppContext,
        enabled: bool,
    ) -> u32 {
        use gpui::{Focusable as _, ParentElement as _};
        use gpui_component::input::{Input, InputState};
        use std::{cell::Cell, rc::Rc};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let input = window.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        let runs = Rc::new(Cell::new(0));
        let count = runs.clone();
        let field = input.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, cx| {
                let count = count.clone();
                let action = crate::components::DefaultAction::new(enabled, move |_, _| {
                    count.set(count.get() + 1);
                });
                dialog
                    .title("Form")
                    .child(Input::new(&field))
                    .footer(
                        crate::components::dialog_footer(cx)
                            .child(action.button("save").label("Save")),
                    )
                    .on_ok(action.confirm())
            });
        });
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            input.read(cx).focus_handle(cx).focus(window, cx);
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("enter");
        runs.get()
    }

    #[gpui::test]
    fn return_in_a_text_input_runs_the_primary_action(cx: &mut gpui::TestAppContext) {
        assert_eq!(return_in_text_input_runs_default_action(cx, true), 1);
    }

    #[gpui::test]
    fn return_in_a_text_input_does_nothing_while_the_primary_action_is_disabled(
        cx: &mut gpui::TestAppContext,
    ) {
        assert_eq!(return_in_text_input_runs_default_action(cx, false), 0);
    }

    /// A dialog opened by a click shows no focus ring on its focused field; a key press brings it.
    #[gpui::test]
    fn focus_ring_in_a_dialog_is_keyboard_only(cx: &mut gpui::TestAppContext) {
        use gpui::{Focusable as _, ParentElement as _};
        use gpui_component::input::{Input, InputState};
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host);
            gpui_component::Root::new(host, window, cx)
        });
        let input = window.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        let field = input.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                dialog.title("Form").child(Input::new(&field))
            });
        });
        window
            .executor()
            .advance_clock(*gpui_component::dialog::ANIMATION_DURATION);
        let rings = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let min = 2.5 * window.scale_factor();
                window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| quad.border_widths.top.0 >= min)
                    .count()
            })
        };
        window.simulate_event(gpui::MouseMoveEvent::default());
        window.update(|window, cx| {
            input.read(cx).focus_handle(cx).focus(window, cx);
        });
        assert_eq!(rings(window), 0, "no ring after a pointer-driven open");
        window.simulate_keystrokes("left");
        assert!(rings(window) > 0, "a key press shows the ring");
    }
}
