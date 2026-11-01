use super::{ActionId, AppDestination, AppShell, Context, KeymapState, ProjectHomeModel, Window};

#[derive(Default)]
pub(super) struct UsableShellReadySignpost {
    scheduled: bool,
    emitted: bool,
}

impl UsableShellReadySignpost {
    fn schedule(&mut self, ready: bool) -> bool {
        if !ready || self.scheduled || self.emitted {
            return false;
        }
        self.scheduled = true;
        true
    }

    fn finish_scheduled_frame(&mut self, ready: bool) -> bool {
        if !self.scheduled {
            return false;
        }
        self.scheduled = false;
        if !ready || self.emitted {
            return false;
        }
        self.emitted = true;
        true
    }
}

impl AppShell {
    pub(super) fn schedule_usable_shell_ready_signpost(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ready = self.usable_shell_ready(cx);
        if !self.usable_shell_ready_signpost.schedule(ready) {
            return;
        }

        cx.on_next_frame(window, |shell, _window, cx| {
            let ready = shell.usable_shell_ready(cx);
            if shell
                .usable_shell_ready_signpost
                .finish_scheduled_frame(ready)
            {
                emit_usable_shell_ready();
            }
        });
    }

    fn usable_shell_ready(&self, cx: &Context<Self>) -> bool {
        if self.capture_mode
            || self.runtime_data_dir.is_none()
            || self.destination != AppDestination::ProjectHome
        {
            return false;
        }
        let (Some(data), Some(home), Some(keymap)) = (
            self.runtime_data.as_ref(),
            self.project_home.as_ref(),
            cx.try_global::<KeymapState>(),
        ) else {
            return false;
        };
        project_home_is_ready_for_launch(data.project(), home)
            && command_palette_shortcut_is_enabled(keymap)
    }
}

fn project_home_is_ready_for_launch(
    runtime_project: hull_core::ProjectId,
    home: &ProjectHomeModel,
) -> bool {
    home.project == runtime_project
        && home.selection.project() == runtime_project
        && home.has_visible_project_identity()
}

fn command_palette_shortcut_is_enabled(keymap: &KeymapState) -> bool {
    crate::keymap::binding(ActionId::OpenCommandPalette).is_some_and(|binding| {
        binding.context == "Anywhere"
            && binding.chord == "secondary-k"
            && keymap.chord(ActionId::OpenCommandPalette) == Some(binding.chord)
            && gpui::Keystroke::parse(binding.chord).is_ok()
    })
}

#[cfg(target_os = "macos")]
fn emit_usable_shell_ready() {
    // This callback follows GPUI's rendered-frame callback. It is not evidence of display or
    // compositor presentation; Instruments Frame Lifetimes must establish that separately.
    unsafe extern "C" {
        fn hull_emit_usable_shell_ready();
    }
    // SAFETY: the C shim emits one fixed, identifier-free Points of Interest event.
    unsafe { hull_emit_usable_shell_ready() };
}

#[cfg(not(target_os = "macos"))]
fn emit_usable_shell_ready() {}

#[cfg(test)]
mod tests {
    
    
    
    




}
