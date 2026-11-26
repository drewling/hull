use gpui::{Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, px};

use super::SettingsView;
use crate::components::settings_section;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};

impl SettingsView {
    pub(super) fn render_tools(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let files_order = [
            "project.read_file",
            "project.write_file",
            "project.edit",
            "project.apply_patch",
            "project.grep",
            "project.glob",
            "project.list_dir",
            "shell",
            "skill",
            "github_skill_install",
            "add_mcp_server",
            "remove_mcp_server",
            "web_search",
            "web_fetch",
            "todo",
        ];
        let team_order = [
            "send_message",
            "project.ask_user",
            "answer_decision",
            "list_projects",
            "project.list_seats",
            "project.list_active_work",
            "project.read_task_result",
            "project.read_work_outcome",
            "project.create_seat",
            "project.rename_seat",
            "project.create_pod",
            "project.rename_pod",
            "project.set_seat_pod",
            "project.set_working_directory",
            "project.update_lead_seat_instructions",
            "project.create_mission",
            "project.list_missions",
            "project.create_slice",
            "project.create_routine",
            "project.create_own_routine",
            "project.list_own_routines",
            "project.cancel_own_routine",
            "project.complete_work",
            "project.cancel_work",
        ];
        let (mut files, mut team): (Vec<_>, Vec<_>) = self
            .builtin_tools
            .iter()
            .partition(|name| files_order.contains(&name.as_str()));
        files.sort_by_key(|name| files_order.iter().position(|item| *item == name.as_str()));
        team.sort_by_key(|name| {
            team_order
                .iter()
                .position(|item| *item == name.as_str())
                .unwrap_or(usize::MAX)
        });
        let column = |title: &'static str, width: f32, names: Vec<&String>| {
            div()
                .w(px(width))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .p(px(spacing::MD))
                .rounded(px(crate::theme::SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .children(names.into_iter().map(|name| {
                            div()
                                .text_size(px(META_SIZE))
                                .line_height(px(crate::theme::tools_settings::LINE_HEIGHT))
                                .whitespace_nowrap()
                                .text_color(theme.text)
                                .child(name.clone())
                        })),
                )
        };
        let content = div()
            .relative()
            .top(px(crate::theme::tools_settings::CONTENT_SHIFT_Y))
            .flex()
            .flex_col()
            .gap(px(spacing::XS - spacing::XXXS))
            .child(
                div()
                    .text_size(px(crate::theme::tools_settings::HEADING_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Built-in tools"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Tools available to Hull and seats. MCP tools add or remove project servers."),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(crate::theme::tools_settings::CONTENT_WIDTH))
                    .flex()
                    .items_start()
                    .gap(px(spacing::XS))
                    .child(column("Files, shell and web", crate::theme::tools_settings::FILES_COLUMN_WIDTH, files))
                    .child(column("Hull and projects", crate::theme::tools_settings::COLUMN_WIDTH, team)),
            );
        settings_section("Tools", "Explore Hull’s built-in tools.", None, content, cx)
            .relative()
            .left(px(
                if window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT) {
                    spacing::XS
                } else {
                    crate::theme::tools_settings::PAGE_SHIFT_X
                },
            ))
            .into_any_element()
    }
}
