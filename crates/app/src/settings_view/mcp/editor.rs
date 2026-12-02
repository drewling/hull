use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_runtime::{
    HostMcpEdit, HostMcpFieldPresence, HostMcpSummary, HostMcpTransport, McpFieldChange,
};
use std::{collections::BTreeMap, rc::Rc};

use super::McpSettingsView;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FieldMode {
    Preserve,
    Replace,
    Clear,
}

pub(super) struct SecretField {
    pub input: Entity<InputState>,
    pub configured: bool,
    pub mode: FieldMode,
    pub mode_before_clear: Option<FieldMode>,
}

impl SecretField {
    fn new(
        configured: bool,
        window: &mut Window,
        cx: &mut Context<McpSettingsView>,
        context: tokio_util::sync::CancellationToken,
        new_entry: bool,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        cx.subscribe(&input, move |view, input, event, cx| {
            if context.is_cancelled() {
                return;
            }
            if matches!(event, InputEvent::Change) {
                if let Some(editor) = &mut view.editor {
                    if !editor.direct_new {
                        for field in [
                            &mut editor.command,
                            &mut editor.args,
                            &mut editor.cwd,
                            &mut editor.endpoint,
                            &mut editor.env,
                            &mut editor.headers,
                        ] {
                            if field.input.entity_id() == input.entity_id()
                                && !field.configured
                                && field.mode != FieldMode::Clear
                            {
                                field.mode = if input.read(cx).value().is_empty() {
                                    FieldMode::Preserve
                                } else {
                                    FieldMode::Replace
                                };
                            }
                        }
                    }
                    editor.intent = Rc::new(());
                }
                view.error = None;
            }
            if matches!(
                event,
                InputEvent::Change | InputEvent::Focus | InputEvent::Blur
            ) {
                cx.notify();
            }
        })
        .detach();
        Self {
            input,
            configured,
            mode_before_clear: None,
            mode: if new_entry {
                FieldMode::Replace
            } else {
                FieldMode::Preserve
            },
        }
    }

    fn value(&self, cx: &gpui::App) -> McpFieldChange<String> {
        match self.mode {
            FieldMode::Preserve => McpFieldChange::Preserve,
            FieldMode::Clear => McpFieldChange::Clear,
            FieldMode::Replace => McpFieldChange::Replace(self.input.read(cx).value().to_string()),
        }
    }

    fn is_absent(&self) -> bool {
        self.mode == FieldMode::Clear || (!self.configured && self.mode == FieldMode::Preserve)
    }

    fn parsed<T: serde::de::DeserializeOwned>(
        &self,
        cx: &gpui::App,
        blank_is_clear: bool,
    ) -> Result<McpFieldChange<T>, ()> {
        match self.value(cx) {
            McpFieldChange::Preserve => Ok(McpFieldChange::Preserve),
            McpFieldChange::Clear => Ok(McpFieldChange::Clear),
            McpFieldChange::Replace(value) if blank_is_clear && value.trim().is_empty() => {
                Ok(McpFieldChange::Clear)
            }
            McpFieldChange::Replace(value) => serde_json::from_str(&value)
                .map(McpFieldChange::Replace)
                .map_err(|_| ()),
        }
    }
}

pub(super) struct McpEditor {
    pub name: Entity<InputState>,
    pub original: Option<(String, String)>,
    pub original_settings: Option<(HostMcpTransport, bool)>,
    pub direct_new: bool,
    pub intent: Rc<()>,
    pub stale: bool,
    pub latest: Option<HostMcpSummary>,
    pub reviewed: bool,
    pub transport: HostMcpTransport,
    pub enabled: bool,
    pub advanced_expanded: bool,
    pub command: SecretField,
    pub args: SecretField,
    pub cwd: SecretField,
    pub endpoint: SecretField,
    pub env: SecretField,
    pub headers: SecretField,
}

impl McpEditor {
    pub fn new(
        summary: Option<&HostMcpSummary>,
        window: &mut Window,
        cx: &mut Context<McpSettingsView>,
        context: tokio_util::sync::CancellationToken,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(summary.map_or("", |item| item.name.as_str()).to_owned())
        });
        let name_context = context.clone();
        cx.subscribe(&name, move |view, _, event, cx| {
            if !name_context.is_cancelled() && matches!(event, InputEvent::Change) {
                if let Some(editor) = &mut view.editor {
                    editor.intent = Rc::new(());
                    if editor.original.is_none() {
                        editor.stale = false;
                    }
                }
                view.error = None;
                cx.notify();
            }
        })
        .detach();
        let fields = summary.map_or(HostMcpFieldPresence::default(), |item| item.fields);
        let new_entry = summary.is_none();
        Self {
            name,
            original: summary.map(|item| (item.name.clone(), item.revision.clone())),
            original_settings: summary.map(|item| (item.transport, item.enabled)),
            direct_new: new_entry,
            intent: Rc::new(()),
            stale: false,
            latest: None,
            reviewed: false,
            transport: summary.map_or(HostMcpTransport::Stdio, |item| item.transport),
            enabled: summary.is_some_and(|item| item.enabled),
            advanced_expanded: false,
            command: SecretField::new(fields.command, window, cx, context.clone(), new_entry),
            args: SecretField::new(fields.args, window, cx, context.clone(), new_entry),
            cwd: SecretField::new(fields.cwd, window, cx, context.clone(), new_entry),
            endpoint: SecretField::new(fields.endpoint, window, cx, context.clone(), new_entry),
            env: SecretField::new(fields.env, window, cx, context.clone(), new_entry),
            headers: SecretField::new(fields.headers, window, cx, context, new_entry),
        }
    }

    pub fn use_current(&mut self, current: &HostMcpSummary) {
        self.intent = Rc::new(());
        self.original = Some((current.name.clone(), current.revision.clone()));
        self.original_settings = Some((current.transport, current.enabled));
        self.command.configured = current.fields.command;
        self.args.configured = current.fields.args;
        self.cwd.configured = current.fields.cwd;
        self.endpoint.configured = current.fields.endpoint;
        self.env.configured = current.fields.env;
        self.headers.configured = current.fields.headers;
        self.stale = false;
        self.latest = None;
        self.reviewed = false;
    }

    pub fn start_as_new(&mut self) {
        self.intent = Rc::new(());
        self.original = None;
        self.original_settings = None;
        self.command.configured = false;
        self.args.configured = false;
        self.cwd.configured = false;
        self.endpoint.configured = false;
        self.env.configured = false;
        self.headers.configured = false;
        self.direct_new = false;
        self.stale = false;
        self.latest = None;
        self.reviewed = false;
    }

    pub fn unchanged(&self, cx: &gpui::App) -> bool {
        self.original.as_ref().is_some_and(|(name, _)| {
            self.name.read(cx).value().trim() == name
                && self.original_settings == Some((self.transport, self.enabled))
                && [
                    &self.command,
                    &self.args,
                    &self.cwd,
                    &self.endpoint,
                    &self.env,
                    &self.headers,
                ]
                .iter()
                .all(|field| field.mode == FieldMode::Preserve)
        })
    }

    pub fn payload(&self, cx: &gpui::App) -> Result<(String, HostMcpEdit), ()> {
        let name = self.name.read(cx).value().trim().to_owned();
        if self.stale || name.is_empty() {
            return Err(());
        }
        let required = match self.transport {
            HostMcpTransport::Stdio => &self.command,
            HostMcpTransport::Http => &self.endpoint,
            HostMcpTransport::Unknown => return Err(()),
        };
        match required.value(cx) {
            McpFieldChange::Preserve if required.configured => {}
            McpFieldChange::Replace(value) if !value.trim().is_empty() => {}
            _ => return Err(()),
        }
        let new_entry = self.original.is_none();
        if self.transport == HostMcpTransport::Stdio {
            if !new_entry && (!self.endpoint.is_absent() || !self.headers.is_absent()) {
                return Err(());
            }
            match self.cwd.value(cx) {
                McpFieldChange::Preserve if self.cwd.configured => {}
                McpFieldChange::Replace(value) if std::path::Path::new(&value).is_absolute() => {}
                _ => return Err(()),
            }
        } else if !new_entry
            && (!self.command.is_absent()
                || !self.args.is_absent()
                || !self.cwd.is_absent()
                || !self.env.is_absent())
        {
            return Err(());
        }
        Ok((
            name,
            HostMcpEdit {
                transport: self.transport,
                command: if new_entry && self.transport == HostMcpTransport::Http {
                    McpFieldChange::Clear
                } else {
                    self.command.value(cx)
                },
                args: if new_entry && self.transport == HostMcpTransport::Http {
                    McpFieldChange::Clear
                } else {
                    self.args.parsed::<Vec<String>>(cx, new_entry)?
                },
                cwd: if new_entry && self.transport == HostMcpTransport::Http {
                    McpFieldChange::Clear
                } else {
                    self.cwd.value(cx)
                },
                endpoint: if new_entry && self.transport == HostMcpTransport::Stdio {
                    McpFieldChange::Clear
                } else {
                    self.endpoint.value(cx)
                },
                env: if new_entry && self.transport == HostMcpTransport::Http {
                    McpFieldChange::Clear
                } else {
                    self.env.parsed::<BTreeMap<String, String>>(cx, new_entry)?
                },
                headers: if new_entry && self.transport == HostMcpTransport::Stdio {
                    McpFieldChange::Clear
                } else {
                    self.headers
                        .parsed::<BTreeMap<String, String>>(cx, new_entry)?
                },
                enabled: self.enabled,
            },
        ))
    }
}
