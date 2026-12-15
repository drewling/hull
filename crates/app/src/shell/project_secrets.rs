use crate::components::{
    ActionSize, ActionVariant, DefaultAction, STANDARD_DIALOG_WIDTH, action_button,
    dialog_close_action, dialog_footer,
};
use crate::dialogs::WindowDialogExt as _;
use crate::runtime_data::RuntimeHostData;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{App, Context, Entity, Render, Task, Window, div, prelude::*, px};
use gpui_component::{
    Disableable as _, WindowExt as _,
    input::{Input, InputContentType, InputState},
};
use hull_core::ProjectId;
use hull_runtime::WebSearchProvider;

struct Secrets {
    data: RuntimeHostData,
    project: ProjectId,
    title: String,
    name: Entity<InputState>,
    key: Entity<InputState>,
    saved: bool,
    error: Option<&'static str>,
    task: Option<Task<()>>,
}

#[derive(Clone, Copy)]
enum Action {
    Load,
    Save,
    Remove,
}

impl Secrets {
    fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        let key = self.key.read(cx).value().trim().to_owned();
        if matches!(action, Action::Save) && (name.is_empty() || key.is_empty()) {
            self.error = Some("Enter a name and API key.");
            cx.notify();
            return;
        }
        let project = self.project;
        let data = self.data.clone();
        let runtime = data.runtime.clone();
        let handle = window.window_handle();
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let provider = WebSearchProvider::Exa;
            let result = data
                .run_on_executor(async move {
                    match action {
                        Action::Load => {
                            runtime.project_web_search_key_name(project, provider).await
                        }
                        Action::Save => runtime
                            .replace_project_web_search_key(project, provider, name, key)
                            .await
                            .map(|()| None),
                        Action::Remove => runtime
                            .remove_project_web_search_key(project, provider)
                            .await
                            .map(|()| None),
                    }
                    .map_err(Into::into)
                })
                .await;
            handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |view, cx| {
                        view.task = None;
                        match result {
                            Ok(saved) if matches!(action, Action::Load) => {
                                view.saved = saved.is_some();
                                view.name.update(cx, |input, cx| {
                                    input.set_value(saved.unwrap_or_default(), window, cx);
                                });
                            }
                            Ok(_) => window.close_dialog(cx),
                            Err(_) => {
                                view.error = Some("Couldn’t access this key. Check that your login Keychain is unlocked.");
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .ok();
        }));
        cx.notify();
    }
}

impl Render for Secrets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let busy = self.task.is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(format!("{} · Web search with Exa", self.title))
            .child(Input::new(&self.name).aria_label("Key name").disabled(busy))
            .child(
                Input::new(&self.key)
                    .aria_label("API key")
                    .content_type(InputContentType::Password)
                    .disabled(busy),
            )
            .child("Stored in Keychain. Only Exa searches in this project use this key.")
            .when_some(self.error, |body, message| {
                body.child(div().text_color(theme.status_error).child(message))
            })
    }
}

pub(super) fn open(
    data: RuntimeHostData,
    project: ProjectId,
    title: String,
    window: &mut Window,
    cx: &mut App,
) {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("Key name"));
    let key = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("Paste API key")
            .masked(true)
    });
    let view = cx.new(|_| Secrets {
        data,
        project,
        title,
        name,
        key,
        saved: false,
        error: None,
        task: None,
    });
    view.update(cx, |view, cx| view.run(Action::Load, window, cx));
    window.open_owned_dialog(cx, move |dialog, _, app| {
        let state = view.read(app);
        let busy = state.task.is_some();
        let weak = view.downgrade();
        let save = DefaultAction::new(!busy, move |window, app| {
            weak.update(app, |v, cx| v.run(Action::Save, window, cx))
                .ok();
        });
        let weak = view.downgrade();
        dialog
            .title("Secrets")
            .width(px(STANDARD_DIALOG_WIDTH))
            .overlay_closable(!busy)
            .keyboard(!busy)
            .close_button(false)
            .child(view.clone())
            .footer(
                dialog_footer(app)
                    .when(state.saved, |row| {
                        row.child(
                            action_button(
                                "remove-project-key",
                                ActionVariant::Quiet,
                                ActionSize::Small,
                            )
                            .label("Remove")
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                weak.update(cx, |v, cx| v.run(Action::Remove, window, cx))
                                    .ok();
                            }),
                        )
                    })
                    .child(dialog_close_action("Cancel", busy))
                    .child(save.button("save-project-key").label(if state.saved {
                        "Replace"
                    } else {
                        "Save"
                    })),
            )
            .on_ok(save.confirm())
    });
}
