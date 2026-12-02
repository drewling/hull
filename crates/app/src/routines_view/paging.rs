use super::*;
use crate::{
    components::{ActionSize, ActionVariant, action_button},
    toast_stack::{Notice, ToastWindowExt as _},
};
use gpui::App;

pub(super) const TOAST_ID: &str = "routine-load-more";

impl RoutinesView {
    pub(crate) fn set_paging_visible(&mut self, visible: bool, window: &mut Window, cx: &mut App) {
        self.paging_visible = visible;
        if !visible {
            window.remove_toast1::<Self>(TOAST_ID, cx);
        }
    }

    pub(super) fn clear_paging_toast(&self, cx: &mut Context<Self>) {
        if matches!(self.state.paging_state, RoutinePagingState::Error(_)) {
            let window = self.window_handle;
            cx.defer(move |cx| {
                // The window may have closed since the reload began.
                window
                    .update(cx, |_, window, cx| {
                        window.remove_toast1::<Self>(TOAST_ID, cx)
                    })
                    .ok();
            });
        }
    }

    pub(super) fn render_page_control(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let offset = self.state.next_offset?;
        let request = self.state.request()?;
        let selection = self.selection;
        let loading = self.state.paging_state == RoutinePagingState::Loading;
        Some(
            action_button(TOAST_ID, ActionVariant::Outline, ActionSize::Default)
                .label(if loading {
                    "Loading more routines…"
                } else {
                    "Load more"
                })
                .loading(loading)
                .disabled(self.state.loading)
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.selection == selection
                        && view.state.request() == Some(request)
                        && view.state.next_offset == Some(offset)
                        && !view.state.loading
                        && view.state.paging_state != RoutinePagingState::Loading
                    {
                        window.remove_toast1::<Self>(TOAST_ID, cx);
                        view.load_more_routines(cx);
                    }
                })),
        )
    }

    pub(super) fn load_more_routines(&mut self, cx: &mut Context<Self>) {
        let Some((request, offset)) = self.state.begin_more(self.selection) else {
            return;
        };
        let selection = self.selection;
        let data = self.data.clone();
        let window = self.window_handle;
        #[cfg(test)]
        let routine_load_gate = self.routine_load_gate.take();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request, offset).await;
            #[cfg(test)]
            if let Some(gate) = &routine_load_gate {
                gate.0.notify_one();
                gate.1.notified().await;
            }
            // Apply the response even if the window is no longer available for a notice.
            let failure = this
                .update(cx, |view, cx| {
                    if !view.state.apply_more(outcome) {
                        return None;
                    }
                    cx.notify();
                    match &view.state.paging_state {
                        RoutinePagingState::Error(failure) if view.paging_visible => {
                            Some(failure.clone())
                        }
                        _ => None,
                    }
                })
                .ok()
                .flatten();
            if let Some(failure) = failure {
                cx.update_window(window, |_, window, cx| {
                    window.push_toast(
                        page_failure_notice(this, selection, (request, offset, failure)),
                        cx,
                    );
                })
                .ok();
            }
            #[cfg(test)]
            if let Some(gate) = routine_load_gate {
                gate.0.notify_one();
            }
        })
        .detach();
    }
}

fn page_failure_notice(
    view: gpui::WeakEntity<RoutinesView>,
    selection: ProjectSelection,
    (request, offset, failure): (CommandId, usize, Rc<()>),
) -> Notice {
    // The shelf can still deliver a click while a dismissed notice fades out.
    let dismissed = Rc::new(std::cell::Cell::new(false));
    let dismissal = dismissed.clone();
    Notice::error()
        .id1::<RoutinesView>(TOAST_ID)
        .message("Couldn’t load more routines.")
        .persistent()
        .with_dismiss("dismiss-routine-page-failure")
        .on_dismiss(move |_, _| dismissal.set(true))
        .action(move |_, _| {
            let view = view.clone();
            let failure = failure.clone();
            let dismissed = dismissed.clone();
            crate::theme::toast_retry("retry-routine-page").on_click(move |_, window, cx| {
                if dismissed.get() {
                    return;
                }
                let started = view.update(cx, |view, cx| {
                    if !view.paging_visible
                        || view.selection != selection
                        || view.state.request() != Some(request)
                        || view.state.next_offset != Some(offset)
                        || view.state.loading
                        || !matches!(&view.state.paging_state, RoutinePagingState::Error(current) if Rc::ptr_eq(current, &failure))
                    {
                        return false;
                    }
                    view.load_more_routines(cx);
                    true
                }).unwrap_or(false);
                if started {
                    window.remove_toast1::<RoutinesView>(TOAST_ID, cx);
                }
            })
        })
}
