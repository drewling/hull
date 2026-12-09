use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use hull_runtime::{HostMcpEdit, HostMcpTransport, McpFieldChange};
use std::{path::PathBuf, rc::Rc};

use super::McpSettingsView;

pub(super) struct McpEditor {
    pub name: Entity<InputState>,
    pub address: Entity<InputState>,
    pub client_id: Entity<InputState>,
    pub client_secret: Entity<InputState>,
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
        let address = cx.new(|cx| InputState::new(window, cx).masked(true));
        let client_id = cx.new(|cx| InputState::new(window, cx));
        let client_secret = cx.new(|cx| InputState::new(window, cx).masked(true));
        for input in [&name, &address, &client_id, &client_secret] {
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
            client_id,
            client_secret,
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
        let client_id = self.client_id.read(cx).value().trim().to_owned();
        let client_secret = self.client_secret.read(cx).value().trim().to_owned();
        let oauth_client = |value: String| {
            if value.is_empty() || self.transport != HostMcpTransport::Http {
                McpFieldChange::Clear
            } else {
                McpFieldChange::Replace(value)
            }
        };
        // A secret belongs to a client ID, so one without the other cannot be saved.
        if self.transport == HostMcpTransport::Http
            && client_id.is_empty()
            && !client_secret.is_empty()
        {
            return Err(());
        }
        let (command, cwd, endpoint) = match self.transport {
            HostMcpTransport::Stdio => (
                McpFieldChange::Replace(address),
                McpFieldChange::Replace(self.cwd.to_str().ok_or(())?.to_owned()),
                McpFieldChange::Clear,
            ),
            HostMcpTransport::Http => (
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
                args: McpFieldChange::Clear,
                env: McpFieldChange::Clear,
                headers: McpFieldChange::Clear,
                client_id: oauth_client(client_id),
                client_secret: oauth_client(client_secret),
                enabled: self.enabled,
            },
        ))
    }
}
