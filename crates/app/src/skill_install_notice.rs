use crate::toast_stack::ToastWindowExt as _;
use std::{cell::RefCell, rc::Rc};

pub(crate) fn install(runtime: hull_runtime::Runtime, cx: &mut gpui::App) {
    let mut presentations = runtime.register_skill_install_surface();
    cx.spawn(async move |cx| {
        while let Some(presentation) = presentations.recv().await {
            let _shown = cx.update(|cx| {
                let Some(window) = cx.active_window() else {
                    return false;
                };
                let destination = presentation.destination().to_owned();
                let presentation = Rc::new(RefCell::new(Some(presentation)));
                window
                    .update(cx, |_, window, cx| {
                        if !window.visibility().is_visible() {
                            return false;
                        }
                        window.push_toast(
                            crate::toast_stack::Notice::default()
                                .message(format!("Installing skill to {destination}"))
                                .show_full_message()
                                .on_full_message(move |_, _| {
                                    // The toast witness has just confirmed that the complete
                                    // destination is painted inside this visible window.
                                    if let Some(presentation) = presentation.borrow_mut().take() {
                                        presentation.acknowledge();
                                    }
                                }),
                            cx,
                        );
                        true
                    })
                    .unwrap_or(false)
            });
        }
    })
    .detach();
}
