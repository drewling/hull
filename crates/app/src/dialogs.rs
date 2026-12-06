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
}

/// Records the dialog the root just opened and focused as the newest one.
fn register_opened_dialog(window: &mut Window, alive: Weak<()>, cx: &mut App) -> FocusHandle {
    let owner = window
        .focused(cx)
        .expect("the root focuses a newly opened dialog");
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
    use gpui::{AppContext as _, Context, IntoElement, Render, Styled as _, div};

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
}
