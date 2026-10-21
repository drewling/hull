use gpui::{
    Context, FocusHandle, FontWeight, Render, Subscription, Window, div, prelude::*, px,
    uniform_list,
};

use crate::{
    fixtures::{FixtureRuntime, FixtureScreen, FixtureSnapshot, LocalFixtureRuntime, SeatFixture},
    theme::{
        BODY_SIZE, CONTROL_RADIUS, GROUP_LABEL_HEIGHT, LABEL_SIZE, META_SIZE, SEAT_ROW_HEIGHT,
        SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH, TITLE_SIZE, Theme,
    },
};

pub struct AppShell {
    snapshot: FixtureSnapshot,
    _appearance_subscription: Subscription,
    focus_handle: FocusHandle,
    overlay_focus_handle: FocusHandle,
    rail_index: usize,
    selected_index: Option<usize>,
    sidebar_overlay: bool,
}

impl AppShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let runtime = LocalFixtureRuntime;
        let snapshot = runtime.snapshot();
        let appearance_subscription =
            cx.observe_window_appearance(window, |_this, _window, cx| cx.notify());
        let focus_handle = cx.focus_handle();
        let overlay_focus_handle = cx.focus_handle();
        focus_handle.focus(window);
        Self {
            snapshot,
            _appearance_subscription: appearance_subscription,
            focus_handle,
            overlay_focus_handle,
            rail_index: 0,
            selected_index: None,
            sidebar_overlay: false,
        }
    }

    fn show_project(&mut self, cx: &mut Context<Self>) {
        self.snapshot = crate::fixtures::fixture_snapshot(FixtureScreen::Populated);
        cx.notify();
    }

    fn show_no_project(&mut self, cx: &mut Context<Self>) {
        self.snapshot = crate::fixtures::fixture_snapshot(FixtureScreen::NoProject);
        cx.notify();
    }
}

#[derive(Clone)]
enum SidebarEntry {
    Group {
        name: &'static str,
        count: usize,
    },
    Seat {
        fixture_index: usize,
        seat: SeatFixture,
    },
}

struct SidebarSelection {
    rail_index: usize,
    selected_index: Option<usize>,
    overlay_focus: Option<(usize, FocusHandle)>,
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance(), false);
        let narrow = window.bounds().size.width < px(960.);
        let sidebar_width = if narrow {
            SIDEBAR_RAIL_WIDTH
        } else {
            SIDEBAR_WIDTH
        };

        let mut root = div()
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .font_family(".AppleSystemUIFont");

        if self.snapshot.screen == FixtureScreen::NoProject {
            root = root.child(project_switcher_only(sidebar_width, &self.snapshot, &theme));
        } else if !self.sidebar_overlay {
            root = root.child(sidebar(
                sidebar_width,
                narrow,
                &self.snapshot,
                &theme,
                SidebarSelection {
                    rail_index: self.rail_index,
                    selected_index: self.selected_index,
                    overlay_focus: None,
                },
                cx.entity().downgrade(),
            ));
        }

        let content = if let Some(index) = self.selected_index {
            selected_seat_placeholder(&self.snapshot, index, &theme).into_any_element()
        } else {
            main_region(&self.snapshot, &theme, cx).into_any_element()
        };
        let mut root = root.child(content);
        if self.sidebar_overlay {
            root = root.child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .h_full()
                    .border_r_1()
                    .border_color(theme.border_strong)
                    .child(sidebar(
                        SIDEBAR_WIDTH,
                        false,
                        &self.snapshot,
                        &theme,
                        SidebarSelection {
                            rail_index: self.rail_index,
                            selected_index: self.selected_index,
                            overlay_focus: Some((
                                self.rail_index,
                                self.overlay_focus_handle.clone(),
                            )),
                        },
                        cx.entity().downgrade(),
                    )),
            );
        }
        root.track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if event.keystroke.modifiers.platform && key == "\\" {
                    this.sidebar_overlay = !this.sidebar_overlay;
                    if this.sidebar_overlay {
                        this.overlay_focus_handle.focus(window);
                    } else {
                        this.focus_handle.focus(window);
                    }
                    cx.notify();
                    return;
                }
                match key {
                    "up" if !this.snapshot.seats.is_empty() => {
                        this.rail_index = this.rail_index.saturating_sub(1);
                        cx.notify();
                    }
                    "down" if !this.snapshot.seats.is_empty() => {
                        this.rail_index = (this.rail_index + 1).min(this.snapshot.seats.len() - 1);
                        cx.notify();
                    }
                    "enter" if !this.snapshot.seats.is_empty() => {
                        this.selected_index = Some(this.rail_index);
                        cx.notify();
                    }
                    "escape" if this.sidebar_overlay => {
                        this.sidebar_overlay = false;
                        cx.notify();
                    }
                    _ => {}
                }
            }))
    }
}

fn sidebar(
    width: f32,
    narrow: bool,
    snapshot: &FixtureSnapshot,
    theme: &Theme,
    selection: SidebarSelection,
    shell: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let mut sidebar = div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border);

    if narrow {
        return narrow_sidebar(
            snapshot,
            theme,
            selection.rail_index,
            selection.selected_index,
            shell,
        );
    }

    let project_name = snapshot.project_name.unwrap_or("No project");
    sidebar = sidebar.child(project_header(project_name, theme));

    if snapshot.screen == FixtureScreen::Loading {
        sidebar = sidebar.child(loading_sidebar(theme));
    } else if snapshot.screen == FixtureScreen::NoSeats {
        sidebar = sidebar.child(
            div()
                .px(px(16.))
                .py(px(12.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("No seats yet"),
        );
    } else {
        let entries = sidebar_entries(&snapshot.seats);
        let length = entries.len();
        let theme = *theme;
        let weak_shell = shell.clone();
        sidebar = sidebar.child(
            uniform_list("seat-roster", length, move |range, _window, _cx| {
                range
                    .map(|index| match &entries[index] {
                        SidebarEntry::Group { name, count } => div()
                            .id(("pod-group", index))
                            .h(px(GROUP_LABEL_HEIGHT))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .text_size(px(LABEL_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!("{name} · {count}"))
                            .into_any_element(),
                        SidebarEntry::Seat {
                            fixture_index,
                            seat,
                        } => {
                            let seat_index = *fixture_index;
                            let weak_shell = weak_shell.clone();
                            let focus_handle = selection
                                .overlay_focus
                                .as_ref()
                                .filter(|(focused_index, _)| *focused_index == seat_index)
                                .map(|(_, handle)| handle);
                            seat_row(
                                seat_index,
                                seat.clone(),
                                &theme,
                                selection.selected_index == Some(seat_index),
                                focus_handle,
                                move |_, _, cx| {
                                    let _ = weak_shell.update(cx, |shell, cx| {
                                        shell.selected_index = Some(seat_index);
                                        shell.rail_index = seat_index;
                                        cx.notify();
                                    });
                                },
                            )
                            .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .flex_1()
            .w_full(),
        );
    }
    sidebar
}

fn narrow_sidebar(
    snapshot: &FixtureSnapshot,
    theme: &Theme,
    rail_index: usize,
    selected_index: Option<usize>,
    shell: gpui::WeakEntity<AppShell>,
) -> gpui::Div {
    let theme = *theme;
    let project_name = snapshot.project_name.unwrap_or("No project");
    let symbols = snapshot
        .seats
        .iter()
        .map(|seat| (seat.status.glyph(), seat.name.clone()))
        .collect::<Vec<_>>();
    div()
        .w(px(SIDEBAR_RAIL_WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .child(rail_project_switcher(project_name, &theme))
        .child(
            uniform_list("seat-rail", symbols.len(), move |range, _window, _cx| {
                range
                    .map(|index| {
                        let (status_glyph, name) = &symbols[index];
                        let selected = selected_index == Some(index);
                        let rail_focus = rail_index == index;
                        let tooltip_name = name.clone();
                        let mut glyph_element = div()
                            .id(("seat-rail", index))
                            .focusable()
                            .focus(|style| style.border_2().border_color(theme.focus))
                            .h(px(SEAT_ROW_HEIGHT))
                            .w(px(SIDEBAR_RAIL_WIDTH))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if selected {
                                theme.selected
                            } else if rail_focus {
                                theme.hover
                            } else {
                                theme.surface
                            })
                            .text_color(theme.status_for_glyph(status_glyph))
                            .child(*status_glyph);
                        if rail_focus {
                            glyph_element = glyph_element.border_2().border_color(theme.focus);
                        }
                        let weak_shell = shell.clone();
                        glyph_element
                            .on_click(move |_, _, cx| {
                                let _ = weak_shell.update(cx, |shell, cx| {
                                    shell.selected_index = Some(index);
                                    shell.rail_index = index;
                                    cx.notify();
                                });
                            })
                            .tooltip(move |_window, cx| {
                                cx.new(|_| TooltipText(tooltip_name.clone(), theme)).into()
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .flex_1()
            .w_full(),
        )
}

fn rail_project_switcher(project_name: &'static str, theme: &Theme) -> impl IntoElement {
    let theme = *theme;
    let initial = project_name
        .chars()
        .next()
        .unwrap_or('?')
        .to_ascii_uppercase();
    div()
        .id("rail-project-switcher")
        .h(px(56.))
        .w(px(SIDEBAR_RAIL_WIDTH))
        .pt(px(24.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(BODY_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial.to_string())
        .tooltip(move |_window, cx| {
            cx.new(|_| TooltipText(project_name.to_owned(), theme))
                .into()
        })
}

fn project_header(project_name: &str, theme: &Theme) -> impl IntoElement {
    div()
        .h(px(56.))
        .px(px(16.))
        .pt(px(24.))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("{project_name}  ⌄")),
        )
}

fn sidebar_entries(seats: &[SeatFixture]) -> Vec<SidebarEntry> {
    let mut entries = Vec::with_capacity(seats.len() + 5);
    for pod in [Some("core"), Some("ui"), Some("runtime"), Some("qa"), None] {
        let group = seats
            .iter()
            .enumerate()
            .filter(|(_, seat)| seat.pod == pod)
            .collect::<Vec<_>>();
        if group.is_empty() {
            continue;
        }
        let name = pod.unwrap_or("Ungrouped");
        entries.push(SidebarEntry::Group {
            name,
            count: group.len(),
        });
        entries.extend(
            group
                .into_iter()
                .map(|(fixture_index, seat)| SidebarEntry::Seat {
                    fixture_index,
                    seat: seat.clone(),
                }),
        );
    }
    entries
}

fn seat_row(
    index: usize,
    seat: SeatFixture,
    theme: &Theme,
    selected: bool,
    focus_handle: Option<&FocusHandle>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let SeatFixture {
        name,
        status,
        age,
        held,
        pod: _,
    } = seat;
    let status_color = theme.status_color(status);
    let secondary = if held > 0 {
        format!("{held} held")
    } else {
        String::new()
    };
    let mut row = div();
    if let Some(focus_handle) = focus_handle {
        row = row.track_focus(focus_handle);
    }
    row.id(("seat-row", index))
        .on_click(on_click)
        .h(px(SEAT_ROW_HEIGHT))
        .px(px(8.))
        .mx(px(4.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .bg(if selected {
            theme.selected
        } else {
            theme.surface
        })
        .child(div().text_color(status_color).child(status.glyph()))
        .child(
            div()
                .flex_1()
                .overflow_hidden()
                .text_size(px(BODY_SIZE))
                .child(name),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(if secondary.is_empty() {
                    status.label().to_owned()
                } else {
                    format!("{} · {secondary}", status.label())
                }),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child(age),
        )
}

fn project_switcher_only(
    width: f32,
    snapshot: &FixtureSnapshot,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .child(
            div()
                .h(px(56.))
                .px(px(16.))
                .pt(px(24.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(theme.border)
                .child(snapshot.project_name.unwrap_or("No project")),
        )
        .child(
            div()
                .px(px(16.))
                .py(px(12.))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Recent projects"),
        )
        .children(snapshot.recent_projects.iter().map(|project| {
            div()
                .h(px(SEAT_ROW_HEIGHT))
                .px(px(16.))
                .flex()
                .items_center()
                .child(*project)
        }))
}

fn loading_sidebar(theme: &Theme) -> impl IntoElement {
    div()
        .px(px(12.))
        .pt(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(skeleton(theme, 120.))
        .child(skeleton(theme, 176.))
        .child(skeleton(theme, 148.))
}

fn skeleton(theme: &Theme, width: f32) -> impl IntoElement {
    div()
        .h(px(SEAT_ROW_HEIGHT))
        .w(px(width))
        .rounded(px(6.))
        .bg(theme.hover)
}

fn main_region(snapshot: &FixtureSnapshot, theme: &Theme, cx: &mut Context<AppShell>) -> gpui::Div {
    let content = match snapshot.screen {
        FixtureScreen::NoProject => {
            empty_state("No project open", "Open a folder to see its seats.", theme).child(
                action_button(
                    "Open project…  ⌘O",
                    theme,
                    cx.listener(|this, _, _, cx| {
                        this.show_project(cx);
                    }),
                ),
            )
        }
        FixtureScreen::Loading => div().size_full(),
        FixtureScreen::LoadError => empty_state(
            "Couldn't load Hull",
            "The project directory is unavailable.",
            theme,
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .child(action_button(
                    "Retry",
                    theme,
                    cx.listener(|this, _, _, cx| this.show_project(cx)),
                ))
                .child(action_button(
                    "Choose another project",
                    theme,
                    cx.listener(|this, _, _, cx| this.show_no_project(cx)),
                )),
        ),
        FixtureScreen::NoSeats => empty_state(
            "No seats yet",
            "Seats appear here after they join this project.",
            theme,
        ),
        FixtureScreen::Disconnected => div()
            .size_full()
            .flex()
            .flex_col()
            .child(disconnected_banner(theme))
            .child(empty_state(
                "Select a seat",
                "Choose a seat from the sidebar.",
                theme,
            )),
        FixtureScreen::Populated => empty_state(
            "Select a seat",
            "Choose a seat from the sidebar to view its activity.",
            theme,
        ),
    };
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.bg)
        .child(content)
}

fn selected_seat_placeholder(
    snapshot: &FixtureSnapshot,
    index: usize,
    theme: &Theme,
) -> impl IntoElement {
    let name = snapshot
        .seats
        .get(index)
        .map_or_else(|| "Seat".to_owned(), |seat| seat.name.clone());
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child("Seat details are coming in the next UI increment."),
        )
}

struct TooltipText(String, Theme);

impl Render for TooltipText {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p(px(8.))
            .rounded(px(6.))
            .bg(self.1.raised)
            .text_color(self.1.text)
            .child(self.0.clone())
    }
}

fn empty_state(title: &'static str, body: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child(body),
        )
}

fn action_button(
    label: &'static str,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(label)
        .focusable()
        .focus(|style| style.border_2().border_color(theme.focus))
        .on_click(on_click)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .child(label)
}

fn disconnected_banner(theme: &Theme) -> impl IntoElement {
    div()
        .h(px(28.))
        .w_full()
        .px(px(12.))
        .flex()
        .items_center()
        .bg(theme.surface)
        .text_size(px(META_SIZE))
        .text_color(theme.status_waiting)
        .child("Lost connection to the Hull runtime · showing last known state · Reconnecting…")
}

impl Theme {
    fn status_color(self, status: crate::fixtures::SeatStatus) -> gpui::Rgba {
        use crate::fixtures::SeatStatus;
        match status {
            SeatStatus::Running => self.status_running,
            SeatStatus::Waiting | SeatStatus::Stale => self.status_waiting,
            SeatStatus::Idle => self.text_faint,
            SeatStatus::Failed => self.status_error,
            SeatStatus::Human => self.status_human,
        }
    }

    fn status_for_glyph(self, glyph: &str) -> gpui::Rgba {
        match glyph {
            "●" => self.status_running,
            "◐" | "◌" => self.status_waiting,
            "×" => self.status_error,
            "■" => self.status_human,
            _ => self.text_faint,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SidebarEntry, sidebar_entries};
    use crate::fixtures::{FixtureScreen, fixture_snapshot};
    use crate::theme::{GROUP_LABEL_HEIGHT, SEAT_ROW_HEIGHT};

    #[test]
    fn grouped_sidebar_rows_keep_their_fixture_seat_indices() {
        let snapshot = fixture_snapshot(FixtureScreen::Populated);
        let entries = sidebar_entries(&snapshot.seats);
        let indices = entries
            .into_iter()
            .filter_map(|entry| match entry {
                SidebarEntry::Seat { fixture_index, .. } => Some(fixture_index),
                SidebarEntry::Group { .. } => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(indices.len(), snapshot.seats.len());
        assert_eq!(indices, (0..snapshot.seats.len()).collect::<Vec<_>>());
    }

    #[test]
    fn uniform_roster_entries_share_the_same_height() {
        assert_eq!(GROUP_LABEL_HEIGHT, SEAT_ROW_HEIGHT);
        assert_eq!(SEAT_ROW_HEIGHT, 28.0);
    }
}
