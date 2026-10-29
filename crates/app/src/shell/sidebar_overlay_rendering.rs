use super::widgets::{SidebarOverlayAnchor, sidebar_overlay};
#[allow(clippy::wildcard_imports)]
use super::*;

impl AppShell {
    pub(super) fn render_project_flyout(
        &self,
        focus: FocusVisibility,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shell = cx.entity().downgrade();
        let panel = sidebar_overlay(
            window,
            cx,
            &self.snapshot,
            &self.project_items,
            self.runtime_data.as_ref().map(RuntimeProjectData::project),
            self.project_home.as_ref(),
            self.project_list_loading,
            self.project_list_error,
            self.project_list_next_offset,
            self.project_command_task.is_some(),
            self.project_menu,
            self.project_notice.as_deref(),
            self.inbox_count,
            theme,
            &SidebarSelection {
                rail_index: self.rail_index,
                keyboard_navigation_active: self.ui.roster.keyboard_navigation_active,
                selected_index: self.selected_index,
                hull_conversation_unread: self.hull_conversation_unread,
                overlay_focus: None,
                project_rail_focus: self.project_rail_focus.clone(),
                project_tree_focus: self.project_tree_focus.clone(),
                project_overlay_open: true,
                project_tree_expanded: self.project_tree_expanded,
                destination: self.destination,
            },
            &shell,
            project_switcher_header(
                self.snapshot.project_name.as_deref().unwrap_or("Hull"),
                &self.project_items,
                self.runtime_data.as_ref().map(RuntimeProjectData::project),
                crate::sidebar::PROJECT_OVERLAY_WIDTH,
                self.project_command_task.is_some(),
                self.ui.switcher_open,
                focus.project_switcher,
                self.ui.appearance_override,
                self.ui.increase_contrast,
                theme,
                &shell,
                self.switcher_menu.clone(),
            ),
            &self.provider_usage,
            SidebarOverlayAnchor::Rail,
        )
        .into_any_element();
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(
                        SIDEBAR_RAIL_WIDTH + crate::sidebar::PROJECT_OVERLAY_WIDTH
                    ))
                    .right_0()
                    .bg(theme.sidebar_flyout_scrim),
            )
            .child(panel)
            .into_any_element()
    }
}
