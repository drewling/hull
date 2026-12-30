use crate::components::{
    ActionSize, ActionVariant, DefaultAction, STANDARD_DIALOG_WIDTH, action_button,
    dialog_close_action, dialog_footer,
};
use crate::dialogs::WindowDialogExt as _;
use crate::runtime_data::RuntimeHostData;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{App, Context, Entity, Focusable, Render, Task, Window, div, prelude::*, px};
use gpui_component::{
    Disableable as _,
    input::{Input, InputContentType, InputState},
};
use hull_core::ProjectId;

struct Secrets {
    data: RuntimeHostData,
    project: ProjectId,
    title: String,
    name: Entity<InputState>,
    key: Entity<InputState>,
    saved: Vec<String>,
    legacy_removed: bool,
    error: Option<&'static str>,
    task: Option<Task<()>>,
}

#[derive(Clone, Copy)]
enum Action {
    Load,
    Save,
    Remove,
    RemoveLegacy,
}

impl Secrets {
    fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        let key = self.key.read(cx).value().to_string();
        if matches!(action, Action::Save)
            && hull_runtime::Runtime::validate_project_secret(&name, &key).is_err()
        {
            self.error = Some(if key.is_empty() || key.contains('\0') {
                "Enter a value."
            } else {
                "Use letters, digits and underscores. Start with a letter or underscore."
            });
            cx.notify();
            return;
        }
        let project = self.project;
        let data = self.data.clone();
        let runtime = data.runtime.clone();
        let handle = window.window_handle();
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .run_on_executor(async move {
                    match action {
                        Action::Load => (),
                        Action::Save => {
                            runtime.set_project_secret(project, name, Some(key)).await?
                        }
                        Action::Remove => runtime.set_project_secret(project, name, None).await?,
                        Action::RemoveLegacy => {
                            runtime.remove_legacy_project_search_key(project).await?
                        }
                    }
                    runtime
                        .project_secret_names(project)
                        .await
                        .map_err(Into::into)
                })
                .await;
            handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |view, cx| {
                        view.task = None;
                        match result {
                            Ok(names) => {
                                view.saved = names;
                                if matches!(action, Action::RemoveLegacy) {
                                    view.legacy_removed = true;
                                }
                                for field in [&view.name, &view.key] {
                                    field.update(cx, |input, cx| input.set_value("", window, cx));
                                }
                            }
                            Err(_) => {
                                view.error = Some(if cfg!(windows) {
                                    "Check Windows Credential Manager and try again."
                                } else {
                                    "Unlock your login Keychain and try again."
                                });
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
            .child(self.title.clone())
            .child(if self.legacy_removed {
                div().child("Old search key removed.")
            } else {
                div().child(
                    action_button("legacy", ActionVariant::Default, ActionSize::Small)
                        .label("Remove old search key")
                        .disabled(busy)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.run(Action::RemoveLegacy, window, cx)
                        })),
                )
            })
            .when(!self.saved.is_empty(), |body| {
                body.child(
                    div()
                        .id("saved-secrets")
                        .flex()
                        .flex_wrap()
                        .gap(px(spacing::XS))
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .children(self.saved.iter().enumerate().map(|(i, name)| {
                            let name = name.clone();
                            action_button(("secret", i), ActionVariant::Default, ActionSize::Small)
                                .label(name.clone())
                                .disabled(busy)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.name.update(cx, |input, cx| {
                                        input.set_value(name.clone(), window, cx)
                                    });
                                    view.key.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                        input.focus_handle(cx).focus(window, cx);
                                    });
                                    view.error = None;
                                    cx.notify();
                                }))
                        })),
                )
            })
            .child(
                Input::new(&self.name)
                    .aria_label("Variable name")
                    .disabled(busy),
            )
            .child(
                Input::new(&self.key)
                    .aria_label("Secret value")
                    .content_type(InputContentType::Password)
                    .disabled(busy),
            )
            .child(if cfg!(windows) {
                "Saved in Windows Credential Manager. All commands in this project can use these values."
            } else {
                "Saved in Keychain. All commands in this project can use these values."
            })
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
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("Variable name"));
    let key = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("Secret value")
            .masked(true)
    });
    let view = cx.new(|_| Secrets {
        data,
        project,
        title,
        name,
        key,
        saved: Vec::new(),
        legacy_removed: false,
        error: None,
        task: None,
    });
    view.update(cx, |view, cx| {
        cx.observe(&view.name, |_, _, cx| cx.notify()).detach();
        view.run(Action::Load, window, cx)
    });
    window.open_owned_dialog(cx, move |dialog, _, app| {
        let state = view.read(app);
        let busy = state.task.is_some();
        let replacing = state
            .saved
            .iter()
            .any(|s| s == state.name.read(app).value().trim());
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
                    .when(replacing, |row| {
                        row.child(
                            action_button(
                                "remove-project-key",
                                ActionVariant::Default,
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
                    .child(dialog_close_action("Done", busy))
                    .child(save.button("save-project-key").label(if replacing {
                        "Replace"
                    } else {
                        "Save"
                    })),
            )
            .on_ok(save.confirm())
    });
}
