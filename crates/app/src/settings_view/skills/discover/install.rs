use super::{CandidateInstallState, DiscoverSkillsView, safe_path_text, safe_text};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, WeakEntity, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable, WindowExt,
    button::Button,
    dialog::{DialogAction, DialogClose, DialogContent, DialogFooter},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_runtime::skills::discovery::{GitHubSkillCandidate, GitHubSkillInstallIssue};
use hull_runtime::{SkillSourceScope, SkillSourceView};

const READY_INSTALL_ACTION_WIDTH: f32 = 114.0;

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
    window.open_dialog(app, move |dialog, _, app| {
        let Some(view) = weak.upgrade() else {
            return dialog;
        };
        let display = install_dialog_display(view.read(app), &candidate);
        let footer = render_install_footer(&display, &candidate_key);
        let action_destination = display.selected.clone();
        let action_ready = matches!(display.status, InstallDialogStatus::Ready);
        let content_weak = weak.clone();
        let content_candidate = candidate.clone();
        let action_weak = weak.clone();
        let action_candidate = candidate.clone();
        dialog
            .title("Add skill")
            .width(px(crate::components::DIALOG_WIDTH))
            .content(move |content, _, app| {
                render_install_content(
                    content,
                    &display,
                    &content_candidate,
                    content_weak.clone(),
                    app,
                )
            })
            .footer(footer)
            .on_ok(move |_, _, app| {
                action_weak
                    .update(app, |view, cx| {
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
    weak: WeakEntity<DiscoverSkillsView>,
    cx: &mut gpui::App,
) -> DialogContent {
    let theme = cx.hull_theme();
    content.child(
        div()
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
            .child(render_candidate_metadata(candidate, theme, true))
            .child(div().h(px(1.)).bg(theme.border))
            .child(div().child("Add to"))
            .child(render_destination_picker(
                display.sources.clone(),
                display.selected.as_ref().map(|source| &source.id),
                candidate.clone(),
                weak,
                display.busy,
            ))
            .when_some(display.target.clone(), |content, path| {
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
                                .w_full()
                                .min_w_0()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text)
                                .whitespace_nowrap()
                                .text_ellipsis_start()
                                .child(path),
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
            .child(div().text_color(theme.text_muted).child(display.message.clone())),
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
                    Button::new("github-skill-source")
                        .label("View source")
                        .map(|button| {
                            crate::components::apply_action_variant(
                                button,
                                crate::components::ActionVariant::Ghost,
                            )
                        })
                        .small()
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

fn valid_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn candidate_source_url(candidate: &GitHubSkillCandidate) -> Option<url::Url> {
    let path_parts = candidate.skill_path.split('/').collect::<Vec<_>>();
    if !safe_source_segment(&candidate.repository.owner)
        || !safe_source_segment(&candidate.repository.repo)
        || !valid_commit(&candidate.commit_sha)
        || candidate.skill_path.len() > 1024
        || path_parts.len() > 32
        || path_parts.iter().any(|part| !safe_source_segment(part))
    {
        return None;
    }
    let mut url = url::Url::parse("https://github.com/").ok()?;
    let mut segments = url.path_segments_mut().ok()?;
    segments
        .pop_if_empty()
        .push(&candidate.repository.owner)
        .push(&candidate.repository.repo)
        .push("tree")
        .push(&candidate.commit_sha);
    for part in path_parts {
        segments.push(part);
    }
    drop(segments);
    Some(url)
}

fn safe_source_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 1024
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains(':')
        && !segment
            .chars()
            .any(|character| !super::is_safe_display_character(character))
}

fn render_install_footer(display: &InstallDialogDisplay, candidate_key: &str) -> DialogFooter {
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
    DialogFooter::new()
        .child(DialogClose::new().trigger(|button| {
            crate::components::style_action_button(
                button.label("Cancel"),
                crate::components::ActionVariant::Outline,
                crate::components::ActionSize::Default,
            )
            .w(px(crate::components::DIALOG_SECONDARY_ACTION_WIDTH))
        }))
        .child(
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
    weak: WeakEntity<DiscoverSkillsView>,
    busy: bool,
) -> AnyElement {
    let selected = sources
        .iter()
        .find(|source| Some(&source.id) == selected_id);
    let label = selected.map_or_else(|| "No destination".to_owned(), destination_label);
    let selected_id = selected_id.cloned();
    Button::new("github-skill-destination")
        .label(label)
        .map(|button| {
            crate::components::apply_action_variant(
                button,
                crate::components::ActionVariant::Outline,
            )
        })
        .w_full()
        .disabled(sources.is_empty() || busy)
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
                        let checked = selected_id.as_ref() == Some(&source.id);
                        menu.item(
                            PopupMenuItem::new(destination_label(&source))
                                .checked(checked)
                                .disabled(busy)
                                .on_click(move |_, _, app| {
                                    weak.update(app, |view, cx| {
                                        view.preview_install(candidate.clone(), source.clone(), cx)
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
