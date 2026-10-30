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
    use super::*;
    use crate::project_home::{ProjectHomeSeat, ProjectHomeSection};
    use hull_core::{ProjectId, ViewAvailability};
    use hull_runtime::ProjectRecord;

    #[test]
    fn readiness_signpost_retries_if_readiness_changes_and_emits_only_once() {
        let mut signpost = UsableShellReadySignpost::default();

        assert!(!signpost.finish_scheduled_frame(true));
        assert!(!signpost.schedule(false));
        assert!(signpost.schedule(true));
        assert!(!signpost.schedule(true));
        assert!(!signpost.finish_scheduled_frame(false));

        assert!(signpost.schedule(true));
        assert!(signpost.finish_scheduled_frame(true));
        assert!(!signpost.schedule(true));
        assert!(!signpost.finish_scheduled_frame(true));
    }

    #[test]
    fn readiness_requires_selected_runtime_project_and_enabled_cmd_k() {
        let project = ProjectId::new();
        let selection =
            super::super::runtime_data::ProjectSelection::new(project, hull_core::CommandId::new());
        let mut home = ProjectHomeModel::new(selection, "Fallback");
        home.metadata = ProjectHomeSection::Ready(ProjectRecord {
            id: project,
            name: "Launch Fixture".to_owned(),
            root: None,
            created_at: None,
        });
        let seat = hull_core::SeatView {
            project,
            seat: hull_core::SeatId::new(),
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "Launch Seat".to_owned(),
            lifecycle: ViewAvailability::Unknown,
            attention: hull_core::SeatAttention::None,
            current_task: ViewAvailability::Unknown,
            current_run: ViewAvailability::Unknown,
            route_label: ViewAvailability::Unknown,
            last_activity: hull_core::LastActivity::Unknown,
            usage: ViewAvailability::Unknown,
            delivery: hull_core::SeatDeliveryControl {
                desired_policy: ViewAvailability::Unknown,
                effective_guard: hull_core::DeliveryGuardState::Unknown,
                execution: hull_core::ExecutionState::Unknown,
                quiescence: hull_core::QuiescenceState::Unknown,
                control_revision: ViewAvailability::Unknown,
                held_delivery_count: ViewAvailability::Unknown,
                reason: None,
            },
        };
        home.seats = ProjectHomeSection::Ready(vec![ProjectHomeSeat {
            view: seat,
            role: Some("builder".to_owned()),
            pod: None,
        }]);
        assert!(project_home_is_ready_for_launch(project, &home));
        assert!(!project_home_is_ready_for_launch(ProjectId::new(), &home));
        let settings = tempfile::tempdir().expect("temporary settings directory");
        assert!(command_palette_shortcut_is_enabled(
            &KeymapState::with_path(settings.path().join("keymap.json"))
        ));
    }

    #[test]
    fn empty_keymap_path_keeps_sidebar_state_out_of_the_working_directory() {
        let path = super::super::sidebar_tree_state_path(std::path::Path::new(""));
        assert!(path.starts_with(std::env::temp_dir()));
        assert_ne!(path, std::path::PathBuf::from("sidebar.json"));
    }
}
