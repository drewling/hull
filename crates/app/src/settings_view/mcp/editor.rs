use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_runtime::{HostMcpEdit, HostMcpTransport, McpFieldChange};
use std::{path::PathBuf, rc::Rc};

use super::McpSettingsView;

pub(super) struct McpEditor {
    pub name: Entity<InputState>,
    pub address: Entity<InputState>,
    pub transport: HostMcpTransport,
    pub enabled: bool,
    pub intent: Rc<()>,
    pub cwd: PathBuf,
}

impl McpEditor {
    pub fn new(
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<McpSettingsView>,
        context: tokio_util::sync::CancellationToken,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let address = cx.new(|cx| InputState::new(window, cx));
        for input in [&name, &address] {
            let context = context.clone();
            cx.subscribe(input, move |view, _, event, cx| {
                if !context.is_cancelled() && matches!(event, InputEvent::Change) {
                    if let Some(editor) = &mut view.editor {
                        editor.intent = Rc::new(());
                    }
                    view.error = None;
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            name,
            address,
            transport: HostMcpTransport::Stdio,
            enabled: false,
            intent: Rc::new(()),
            cwd,
        }
    }

    pub fn payload(&self, cx: &gpui::App) -> Result<(String, HostMcpEdit), ()> {
        let name = self.name.read(cx).value().trim().to_owned();
        let address = self.address.read(cx).value().trim().to_owned();
        if name.is_empty() || address.is_empty() {
            return Err(());
        }
        let (command, args, cwd, endpoint) = match self.transport {
            HostMcpTransport::Stdio => {
                let mut words = shlex::split(&address).ok_or(())?.into_iter();
                let command = words.next().ok_or(())?;
                (
                    McpFieldChange::Replace(command),
                    McpFieldChange::Replace(words.collect()),
                    McpFieldChange::Replace(self.cwd.to_str().ok_or(())?.to_owned()),
                    McpFieldChange::Clear,
                )
            }
            HostMcpTransport::Http => (
                McpFieldChange::Clear,
                McpFieldChange::Clear,
                McpFieldChange::Clear,
                McpFieldChange::Replace(address),
            ),
            HostMcpTransport::Unknown => return Err(()),
        };
        Ok((
            name,
            HostMcpEdit {
                transport: self.transport,
                command,
                cwd,
                endpoint,
                args,
                env: McpFieldChange::Clear,
                headers: McpFieldChange::Clear,
                enabled: self.enabled,
            },
        ))
    }
}
