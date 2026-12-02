use super::{
    CandidateInstallState, DiscoverSkillsView, safe_path_text, safe_text,
    source::{candidate_source_url, valid_commit},
};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, WeakEntity, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable, WindowExt,
    button::Button,
    dialog::{DialogAction, DialogContent, DialogFooter},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement as _,
    tooltip::{ManagedTooltipExt as _, Tooltip},
};
use gpui_kit::TestSupportExt as _;
use hull_runtime::skills::discovery::{GitHubSkillCandidate, GitHubSkillInstallIssue};
use hull_runtime::{SkillSourceScope, SkillSourceView};
use std::{cell::Cell, rc::Rc};

const READY_INSTALL_ACTION_WIDTH: f32 = 114.0;
type PreviewFocusRegions = [(gpui::FocusHandle, Rc<Cell<bool>>); 2];

#[derive(Clone)]
struct InstallDialogDisplay {
    sources: Vec<SkillSourceView>,
    selected: Option<SkillSourceView>,
    busy: bool,
    status: InstallDialogStatus,
    target: Option<String>,
    message: String,
}

#[derive(Clone, Copy)]
enum InstallDialogStatus {
    Idle,
    Checking,
    Ready,
    Installing,
    Installed,
}

pub(super) fn render_candidate_install_dialog(
    view: &DiscoverSkillsView,
    candidate: &GitHubSkillCandidate,
    cx: &mut Context<DiscoverSkillsView>,
) -> AnyElement {
    let display = install_dialog_display(view, candidate);
    let candidate_key = format!(
        "{}-{}-{}-{}",
        candidate.repository.owner,
        candidate.repository.repo,
        candidate.commit_sha.chars().take(8).collect::<String>(),
        candidate
            .skill_path
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join("")
    );
    let weak = cx.weak_entity();
    let keyboard_weak = weak.clone();
    let keyboard_candidate = candidate.clone();
    let keyboard_key = candidate_key.clone();
    let trigger =
        render_install_trigger(&display, &candidate_key).on_click(move |event, window, app| {
            if matches!(event, gpui::ClickEvent::Keyboard(_)) && !window.has_active_dialog(app) {
                open_install_dialog(
                    window,
                    app,
                    keyboard_weak.clone(),
                    keyboard_candidate.clone(),
                    keyboard_key.clone(),
                );
            }
        });
    let candidate = candidate.clone();
    gpui_kit::base::DialogTrigger::new(trigger)
        .on_open(move |window, app| {
            open_install_dialog(
                window,
                app,
                weak.clone(),
                candidate.clone(),
                candidate_key.clone(),
            );
        })
        .into_any_element()
}

fn open_install_dialog(
    window: &mut gpui::Window,
    app: &mut gpui::App,
    weak: WeakEntity<DiscoverSkillsView>,
    candidate: GitHubSkillCandidate,
    candidate_key: String,
) {
    let Some(opening_view) = weak.upgrade() else {
        return;
    };
    let host = opening_view.read(app).data.clone();
    let project = opening_view.read(app).project;
    let context = opening_view.read(app).install_context.clone();
    let scroll = gpui::ScrollHandle::new();
    let focus = [
        (app.focus_handle(), Rc::new(Cell::new(false))),
        (app.focus_handle(), Rc::new(Cell::new(false))),
    ];
    window.open_dialog(app, move |dialog, _, app| {
        let scroll = scroll.clone();
        let focus = focus.clone();
        let Some(view) = weak.upgrade() else {
            return dialog;
        };
        let dialog = dialog
            .title("Add skill")
            .width(px(crate::components::STANDARD_DIALOG_WIDTH));
        let footer =
            DialogFooter::new().child(crate::components::dialog_close_action("Cancel", false));
        if context.is_cancelled() {
            return dialog
                .child("Reopen this skill in the current project to check its destination.")
                .footer(footer);
        }
        let display = install_dialog_display(view.read(app), &candidate);
        let footer = render_install_footer(footer, &display, &candidate_key);
        let action_destination = display.selected.clone();
        let action_ready = matches!(display.status, InstallDialogStatus::Ready);
        let content_weak = weak.clone();
        let content_candidate = candidate.clone();
        let action_weak = weak.clone();
        let action_candidate = candidate.clone();
        let content_host = host.clone();
        let action_host = host.clone();
        let content_context = context.clone();
        let action_context = context.clone();
        dialog
            .content(move |content, _, app| {
                render_install_content(
                    content,
                    &display,
                    &content_candidate,
                    (
                        content_weak.clone(),
                        &scroll,
                        &focus,
                        content_host.clone(),
                        project,
                        content_context.clone(),
                    ),
                    app,
                )
            })
            .footer(footer)
            .on_ok(move |_, _, app| {
                action_weak
                    .update(app, |view, cx| {
                        if action_context.is_cancelled()
                            || view.project != project
                            || !action_host.as_ref().is_some_and(|host| {
                                view.data.as_ref().is_some_and(|data| data.same_host(host))
                            })
                        {
                            return;
                        }
                        let display = install_dialog_display(view, &action_candidate);
                        let Some(destination) = action_destination.clone() else {
                            return;
                        };
                        if display.busy
                            || display.selected.as_ref() != Some(&destination)
                            || matches!(
                                display.status,
                                InstallDialogStatus::Installing | InstallDialogStatus::Installed
                            )
                        {
                            return;
                        }
                        if action_ready {
                            if matches!(display.status, InstallDialogStatus::Ready) {
                                view.activate_install(action_candidate.clone(), destination, cx);
                            }
                        } else {
                            view.preview_install(action_candidate.clone(), destination, cx);
                        }
                    })
                    .ok();
                false
            })
    });
}

fn install_dialog_display(
    view: &DiscoverSkillsView,
    candidate: &GitHubSkillCandidate,
) -> InstallDialogDisplay {
    let matching = view
        .install
        .as_ref()
        .filter(|install| install.candidate == *candidate);
    let sources = view.destinations.clone();
    let selected = matching
        .and_then(|install| {
            sources
                .iter()
                .find(|source| source.id == install.destination.id)
                .cloned()
        })
        .or_else(|| sources.first().cloned());
    let state = matching
        .filter(|install| selected.as_ref() == Some(&install.destination))
        .map(|install| &install.state);
    let status = match state {
        Some(CandidateInstallState::Previewing) => InstallDialogStatus::Checking,
        Some(CandidateInstallState::Ready { .. }) => InstallDialogStatus::Ready,
        Some(CandidateInstallState::Installing(_)) => InstallDialogStatus::Installing,
        Some(CandidateInstallState::Installed(_)) => InstallDialogStatus::Installed,
        _ => InstallDialogStatus::Idle,
    };
    let target = state.and_then(|state| match state {
        CandidateInstallState::Ready { target_path, .. }
        | CandidateInstallState::Conflict(target_path)
        | CandidateInstallState::Installing(target_path)
        | CandidateInstallState::Installed(target_path) => Some(safe_path_text(target_path)),
        _ => None,
    });
    let message = state.map(install_state_message).unwrap_or_else(|| {
        "Check the Runtime-resolved destination before adding this skill. Existing folders are never overwritten.".to_owned()
    });
    InstallDialogDisplay {
        sources,
        selected,
        busy: view.busy,
        status,
        target,
        message,
    }
}

fn render_install_trigger(display: &InstallDialogDisplay, candidate_key: &str) -> Button {
    let label = match display.status {
        InstallDialogStatus::Ready => "Review add",
        InstallDialogStatus::Installing => "Adding…",
        InstallDialogStatus::Installed => "Added",
        InstallDialogStatus::Checking => "Checking…",
        InstallDialogStatus::Idle if display.busy => "Working…",
        InstallDialogStatus::Idle => "Add",
    };
    crate::components::action_button(
        format!("add-github-skill-{candidate_key}"),
        crate::components::ActionVariant::Outline,
        crate::components::ActionSize::Default,
    )
    .label(label)
    .disabled(
        display.busy
            || matches!(
                display.status,
                InstallDialogStatus::Installing | InstallDialogStatus::Installed
            ),
    )
}

fn render_install_content(
    content: DialogContent,
    display: &InstallDialogDisplay,
    candidate: &GitHubSkillCandidate,
    (weak, scroll, focus, host, project, context): (
        WeakEntity<DiscoverSkillsView>,
        &gpui::ScrollHandle,
        &PreviewFocusRegions,
        Option<super::RuntimeHostData>,
        Option<hull_core::ProjectId>,
        tokio_util::sync::CancellationToken,
    ),
    cx: &mut gpui::App,
) -> DialogContent {
    let [
        (source_focus, source_seen),
        (destination_focus, destination_seen),
    ] = focus;
    let theme = cx.hull_theme();
    let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(safe_text(&candidate.name)),
            )
            .child(
                crate::components::focus_reveal_region(scroll.clone(), source_focus, source_seen)
                    .w_full()
                    .child(render_candidate_metadata(candidate, theme, true)),
            )
            .child(div().h(px(1.)).bg(theme.border))
            .child(div().child("Add to"))
            .child(
                crate::components::focus_reveal_region(scroll.clone(), destination_focus, destination_seen)
                    .w_full()
                    .child(render_destination_picker(
                        display.sources.clone(),
                        display.selected.as_ref().map(|source| &source.id),
                        candidate.clone(),
                        (weak, host, project, context),
                        (display.busy, cx),
                    )),
            )
            .when_some(display.target.clone(), |content, path| {
                let (parent, target) = match path.rsplit_once('/') {
                    Some((parent, target)) => (Some(format!("{parent}/")), target.to_owned()),
                    None => (None, path.clone()),
                };
                let tooltip = path.clone();
                content.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXS))
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Destination"),
                        )
                        .child(
                            div()
                                .id("skill-install-destination")
                                .role(gpui::Role::Label)
                                .aria_label(path)
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text)
                                .managed_tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                                .when_some(parent, |element, parent| {
                                    element.child(div().w_full().min_w_0().whitespace_nowrap().text_ellipsis_start().child(parent))
                                })
                                .child(div().id("skill-install-target").w_full().min_w_0().whitespace_normal().child(target))
                                .test_support(),
                        ),
                )
            })
            .when(display.sources.is_empty(), |content| {
                content.child(
                    div()
                        .text_color(theme.status_waiting)
                        .child("No User or current project Skills folders are registered. Add a folder in Skills settings first."),
                )
            })
            .child(div().text_color(theme.text_muted).child(display.message.clone()));
    content.min_h_0().overflow_hidden().child(
        div()
            .id("skill-install-preview-scroll")
            .w_full()
            .flex_1()
            .overflow_y_scrollbar()
            .scroll_handle(scroll)
            .child(body),
    )
}

pub(super) fn render_candidate_metadata(
    candidate: &GitHubSkillCandidate,
    theme: crate::theme::Theme,
    preview: bool,
) -> AnyElement {
    let repository = format!(
        "{}/{}",
        safe_text(&candidate.repository.owner),
        safe_text(&candidate.repository.repo),
    );
    let mut metadata = div()
        .flex_1()
        .min_w_0()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted);
    if preview {
        let provenance = if valid_commit(&candidate.commit_sha) {
            format!("{repository} · {}", candidate.commit_sha)
        } else {
            repository
        };
        let path = safe_path_text(std::path::Path::new(&candidate.skill_path));
        metadata = metadata.flex().flex_col().children(
            [
                ("skill-preview-repository-commit", provenance),
                ("skill-preview-path", path),
            ]
            .map(|(id, value)| {
                div()
                    .id(id)
                    .w_full()
                    .role(gpui::Role::Label)
                    .aria_label(value.clone())
                    .child(value)
            }),
        );
    } else {
        let commit = candidate.commit_sha.chars().take(8).collect::<String>();
        let path = safe_text(&candidate.skill_path);
        metadata = metadata.child(format!("{repository} · {path} · {commit}"));
    }
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(metadata)
        .when(preview, |row| {
            row.when_some(candidate_source_url(candidate), |row, url| {
                row.child(
                    crate::components::action_button(
                        "github-skill-source",
                        crate::components::ActionVariant::Ghost,
                        crate::components::ActionSize::Small,
                    )
                    .label("View source")
                    .flex_shrink_0()
                    .icon(Icon::new(IconName::ExternalLink))
                    .accessibility_label("View source on GitHub")
                    .tooltip("Open the skill source on GitHub")
                    .on_click(move |_, _, cx| cx.open_url(url.as_str())),
                )
            })
        })
        .into_any_element()
}

fn render_install_footer(
    footer: DialogFooter,
    display: &InstallDialogDisplay,
    candidate_key: &str,
) -> DialogFooter {
    let action_label = if matches!(display.status, InstallDialogStatus::Ready) {
        "Add skill"
    } else {
        "Check destination"
    };
    let action_enabled = !display.busy
        && !matches!(
            display.status,
            InstallDialogStatus::Installing | InstallDialogStatus::Installed
        )
        && !display.sources.is_empty();
    footer.child(
        DialogAction::new().child(
            Button::new(format!("confirm-add-github-skill-{candidate_key}"))
                .label(action_label)
                .map(|button| {
                    if matches!(display.status, InstallDialogStatus::Ready) {
                        crate::components::style_action_button(
                            button,
                            crate::components::ActionVariant::Primary,
                            crate::components::ActionSize::Default,
                        )
                        .w(px(READY_INSTALL_ACTION_WIDTH))
                    } else {
                        crate::components::style_action_button(
                            button,
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .with_size(gpui_component::Size::Medium)
                    }
                })
                .disabled(!action_enabled),
        ),
    )
}

fn render_destination_picker(
    sources: Vec<SkillSourceView>,
    selected_id: Option<&hull_runtime::skills::SkillSourceId>,
    candidate: GitHubSkillCandidate,
    (weak, host, project, context): (
        WeakEntity<DiscoverSkillsView>,
        Option<super::RuntimeHostData>,
        Option<hull_core::ProjectId>,
        tokio_util::sync::CancellationToken,
    ),
    (busy, cx): (bool, &gpui::App),
) -> AnyElement {
    let selected = sources
        .iter()
        .find(|source| Some(&source.id) == selected_id);
    let label = selected.map_or_else(|| "No destination".to_owned(), destination_label);
    let selected_id = selected_id.cloned();
    let disabled = sources.is_empty() || busy;
    crate::components::select_trigger(Button::new("github-skill-destination"), disabled, cx)
        .label(label)
        .w_full()
        .disabled(disabled)
        .dropdown_menu(move |menu, _, _| {
            sources
                .iter()
                .cloned()
                .fold(
                    menu.check_side(gpui_component::Side::Right)
                        .scrollable(true),
                    |menu, source| {
                        let candidate = candidate.clone();
                        let weak = weak.clone();
                        let host = host.clone();
                        let context = context.clone();
                        let checked = selected_id.as_ref() == Some(&source.id);
                        menu.item(
                            PopupMenuItem::new(destination_label(&source))
                                .checked(checked)
                                .disabled(busy)
                                .on_click(move |_, _, app| {
                                    weak.update(app, |view, cx| {
                                        if !context.is_cancelled()
                                            && view.project == project
                                            && host.as_ref().is_some_and(|host| {
                                                view.data
                                                    .as_ref()
                                                    .is_some_and(|data| data.same_host(host))
                                            })
                                        {
                                            view.preview_install(
                                                candidate.clone(),
                                                source.clone(),
                                                cx,
                                            );
                                        }
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
                .scroll_to_checked()
        })
        .match_trigger_width(true)
        .into_any_element()
}

fn destination_label(source: &SkillSourceView) -> String {
    let scope = match source.scope {
        Some(SkillSourceScope::User) => "User",
        Some(SkillSourceScope::Project(_)) => "Project",
        None => "",
    };
    let root = source.path.as_deref().map_or_else(
        || "folder".to_owned(),
        |path| {
            let tail = path
                .components()
                .filter_map(|component| component.as_os_str().to_str())
                .filter(|part| *part != "/")
                .rev()
                .take(2)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(safe_text)
                .collect::<Vec<_>>()
                .join("/");
            if source.scope == Some(SkillSourceScope::User) {
                format!("~/{tail}")
            } else {
                tail
            }
        },
    );
    format!("{scope} · {root}")
}

fn install_state_message(state: &CandidateInstallState) -> String {
    match state {
        CandidateInstallState::Previewing => "Checking destination…".to_owned(),
        CandidateInstallState::Ready { .. } => {
            "Copies this skill folder and its resources to the selected location. Existing folders are never overwritten.".to_owned()
        }
        CandidateInstallState::Conflict(_) => {
            "An item already exists here. Choose another destination; Hull will not overwrite it.".to_owned()
        }
        CandidateInstallState::PreviewRejected(issue) => {
            format!("{} No files were changed.", install_issue_message(*issue))
        }
        CandidateInstallState::InstallRejected(issue) => format!(
            "{} Check the destination before trying again.",
            install_issue_message(*issue)
        ),
        CandidateInstallState::Installing(_) => "Adding skill…".to_owned(),
        CandidateInstallState::Installed(_) => {
            "Skill added. It is now available in Skills settings.".to_owned()
        }
        CandidateInstallState::Failed(message) => safe_text(message),
    }
}

fn install_issue_message(issue: GitHubSkillInstallIssue) -> &'static str {
    match issue {
        GitHubSkillInstallIssue::SourceNotAdded => {
            "This repository is no longer registered. Refresh Discover before adding."
        }
        GitHubSkillInstallIssue::CandidateChanged => {
            "The candidate changed since it was scanned. Scan the repository again."
        }
        GitHubSkillInstallIssue::RepositoryUnavailable => "The GitHub repository is unavailable.",
        GitHubSkillInstallIssue::AccessDenied => "GitHub denied access to this repository.",
        GitHubSkillInstallIssue::RateLimited => "GitHub rate-limited the request; try again later.",
        GitHubSkillInstallIssue::NetworkUnavailable => "The network is unavailable.",
        GitHubSkillInstallIssue::RequestTimedOut => "The GitHub request timed out.",
        GitHubSkillInstallIssue::InvalidResponse => "GitHub returned an invalid response.",
        GitHubSkillInstallIssue::ResponseTooLarge => "The candidate exceeded the response limit.",
        GitHubSkillInstallIssue::TreeTruncated => "The repository file tree was truncated.",
        GitHubSkillInstallIssue::UnsafePackage => "The candidate contains unsafe paths.",
        GitHubSkillInstallIssue::PackageLimitExceeded => {
            "The candidate package exceeded size limits."
        }
        GitHubSkillInstallIssue::DestinationUnavailable => {
            "Destination unavailable. Choose another destination or check the selected Skills folder."
        }
        GitHubSkillInstallIssue::DestinationChanged => {
            "The destination changed. Choose a destination and preview again."
        }
        GitHubSkillInstallIssue::AtomicNoReplaceUnsupported => {
            "This filesystem cannot safely add a skill without replacing files."
        }
        GitHubSkillInstallIssue::FilesystemFailure => {
            "Hull could not safely write the skill to this destination."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, ScrollDelta, ScrollWheelEvent, point, size};
    use hull_runtime::skills::discovery::GitHubSkillRepositoryId;
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    #[expect(
        clippy::too_many_lines,
        reason = "One wheel and keyboard journey through a bounded dialog."
    )]
    fn long_preview_body_reveals_destination_without_moving_footer(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(true);
        });
        let slot = Rc::new(RefCell::new(None));
        let capture = slot.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let parent = cx.new(|cx| super::super::super::SkillsView::new(None, None, window, cx));
            let view =
                cx.new(|cx| DiscoverSkillsView::new(None, None, parent.downgrade(), window, cx));
            *capture.borrow_mut() = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = slot.borrow().clone().unwrap();
        window.simulate_resize(size(px(760.), px(480.)));
        let candidate = GitHubSkillCandidate {
            repository: GitHubSkillRepositoryId {
                owner: "example".into(),
                repo: "skills".into(),
            },
            commit_sha: "a".repeat(40),
            tree_sha: "b".repeat(40),
            directory_tree_sha: "c".repeat(40),
            skill_path: "example".into(),
            skill_blob_sha: "d".repeat(40),
            name: "long candidate name ".repeat(50),
            description: "fixture".into(),
            file_count: 1,
            total_bytes: 1,
        };
        window.update(|window, cx| {
            open_install_dialog(
                window,
                cx,
                view.downgrade(),
                candidate.clone(),
                "fixture".into(),
            );
            window.draw(cx).clear(cx);
        });
        let (position, footer_top) = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            let footer = items
                .iter()
                .find(|item| item.label() == Some("Cancel"))
                .unwrap()
                .bounds();
            (
                point(footer.center().x, footer.top() - px(100.)),
                footer.top(),
            )
        });
        window.simulate_mouse_move(position, None, gpui::Modifiers::default());
        for _ in 0..8 {
            window.simulate_event(ScrollWheelEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(-180.))),
                ..Default::default()
            });
            window.update(|window, cx| window.draw(cx).clear(cx));
        }
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            let destination = items
                .iter()
                .find(|item| item.label() == Some("No destination"))
                .expect("destination exists");
            assert!(
                destination.visible() && destination.bounds().bottom() <= footer_top,
                "destination is reachable above pinned footer: {:?}",
                destination.bounds()
            );
            let footer = items
                .iter()
                .find(|item| item.label() == Some("Cancel"))
                .unwrap()
                .bounds();
            assert_eq!(footer.top(), footer_top, "footer stays pinned");
            assert!(gpui_component::WindowExt::has_active_dialog(window, cx));
        });
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                let source = SkillSourceView {
                    id: hull_runtime::skills::SkillSourceId("fixture-source".to_owned()),
                    scope: Some(SkillSourceScope::User),
                    path: Some(std::path::PathBuf::from("/tmp/skills")),
                    kind: hull_runtime::SkillSourceKind::Custom,
                    availability: hull_runtime::SkillSourceAvailability::Available,
                    can_unregister: true,
                };
                view.destinations.push(source.clone());
                view.install = Some(super::super::CandidateInstall {
                    candidate: candidate.clone(),
                    destination: source,
                    state: CandidateInstallState::Conflict(std::path::PathBuf::from(format!(
                        "/tmp/skills/{}",
                        "a".repeat(255)
                    ))),
                });
                cx.notify();
            });
        });
        let mut reached_destination = false;
        for _ in 0..20 {
            window.simulate_keystrokes("tab");
            reached_destination = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.label()
                            .is_some_and(|label| label.starts_with("User ·"))
                            && item.focused() == Some(true)
                            && item.visible()
                            && item.bounds().bottom() <= footer_top
                    })
            });
            if reached_destination {
                break;
            }
        }
        assert!(
            reached_destination,
            "Tab reveals the destination inside the scroll viewport"
        );
        for _ in 0..8 {
            window.simulate_event(ScrollWheelEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(-180.))),
                ..Default::default()
            });
            window.update(|window, cx| window.draw(cx).clear(cx));
        }
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let path = format!("/tmp/skills/{}", "a".repeat(255));
            let items = gpui_kit::base::test_support::snapshots(window);
            let destination = items
                .iter()
                .find(|item| item.label() == Some(path.as_str()))
                .unwrap();
            assert!(
                destination.bounds().size.height > px(40.),
                "long final component must wrap"
            );
            assert!(
                destination.visible() && destination.bounds().bottom() <= footer_top,
                "conflicting destination remains visible above the footer: {:?}, footer {footer_top:?}",
                destination.bounds()
            );
            let recheck = items
                .iter()
                .find(|item| item.label() == Some("Check destination"))
                .expect("recheck is present");
            assert!(recheck.visible() && recheck.disabled() != Some(true));
            assert_eq!(
                items
                    .iter()
                    .find(|item| item.label() == Some("Cancel"))
                    .unwrap()
                    .bounds()
                    .top(),
                footer_top
            );
        });
        let mut reached_recheck = false;
        for _ in 0..12 {
            window.simulate_keystrokes("tab");
            reached_recheck = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| {
                        item.label() == Some("Check destination") && item.focused() == Some(true)
                    })
            });
            if reached_recheck {
                break;
            }
        }
        assert!(reached_recheck, "Tab reaches recheck after a conflict");
    }
}
