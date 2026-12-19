use crate::toast_stack::ToastWindowExt as _;

pub(crate) fn install(runtime: hull_runtime::Runtime, cx: &mut gpui::App) {
    let mut presentations = runtime.register_skill_install_surface();
    cx.spawn(async move |cx| {
        while let Some(presentation) = presentations.recv().await {
            let shown = cx.update(|cx| {
                let Some(window) = cx.active_window().filter(|window| window.is_visible()) else {
                    return false;
                };
                window
                    .update(cx, |_, window, cx| {
                        window.push_toast(
                            crate::toast_stack::Notice::default()
                                .message(format!(
                                    "Installing skill to {}",
                                    presentation.destination()
                                ))
                                .on_full_message(move |window, cx| {
                                    window.on_next_frame(move |_, _| presentation.acknowledge());
                                }),
                            cx,
                        );
                    })
                    .is_ok()
            });
            if shown != Ok(true) {
                break;
            }
        }
    })
    .detach();
}
