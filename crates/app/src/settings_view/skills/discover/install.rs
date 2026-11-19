use super::{CandidateInstallState, DiscoverSkillsView, safe_text};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, META_SIZE, spacing};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, WeakEntity, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Sizable, WindowExt,
    button::Button,
    dialog::{Dialog, DialogAction, DialogClose, DialogContent, DialogFooter},
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_runtime::skills::discovery::{GitHubSkillCandidate, GitHubSkillInstallIssue};
use hull_runtime::{SkillSourceScope, SkillSourceView};

#[derive(Clone)]
struct InstallDialogDisplay {
    sources: Vec<SkillSourceView>,
    selected: Option<SkillSourceView>,
    busy: bool,
    checking: bool,
    ready: bool,
    installing: bool,
    installed: bool,
    target: Option<String>,
    message: String,
}

pub(super) fn render_candidate_install_dialog(
    view: &DiscoverSkillsView,
    candidate: GitHubSkillCandidate,
    cx: &mut Context<DiscoverSkillsView>,
) -> AnyElement {
    let display = install_dialog_display(view, &candidate);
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
    let content_weak = weak.clone();
    let action_weak = weak;
    let content_candidate = candidate.clone();
    let action_candidate = candidate.clone();
    let action_destination = display.selected.clone();
    let ready = display.ready;
    let trigger = render_install_trigger(&display, &candidate_key);
    let footer = render_install_footer(&display, &candidate_key);
    Dialog::new(cx)
        .trigger(trigger)
        .title("Add skill")
        .width(px(crate::components::DIALOG_WIDTH))
        .content(move |content, _, cx| {
            render_install_content(
                content,
                display.clone(),
                content_candidate.clone(),
                content_weak.clone(),
                cx,
            )
        })
        .footer(footer)
        .on_ok(move |_, _, app| {
            let Some(destination) = action_destination.clone() else {
                return false;
            };
            action_weak
                .update(app, |view, cx| {
                    if ready {
                        view.activate_install(action_candidate.clone(), destination, cx);
                    } else {
                        view.preview_install(action_candidate.clone(), destination, cx);
                    }
                })
                .ok();
            true
        })
        .into_any_element()
}

fn install_dialog_display(
    view: &DiscoverSkillsView,
    candidate: &GitHubSkillCandidate,
) -> InstallDialogDisplay {
    let matching = view
        .install
        .as_ref()
        .filter(|install| install.candidate == *candidate);
    let state = matching.map(|install| &install.state);
    let sources = view.destinations.clone();
    let selected = matching
        .map(|install| install.destination.clone())
        .or_else(|| sources.first().cloned());
    let checking = matches!(state, Some(CandidateInstallState::Previewing));
    let ready = matches!(state, Some(CandidateInstallState::Ready { .. }));
    let installing = matches!(state, Some(CandidateInstallState::Installing(_)));
    let installed = matches!(state, Some(CandidateInstallState::Installed(_)));
    let target = state.and_then(|state| match state {
        CandidateInstallState::Ready { target_path, .. }
        | CandidateInstallState::Conflict(target_path)
        | CandidateInstallState::Installing(target_path)
        | CandidateInstallState::Installed(target_path) => {
            Some(safe_text(&target_path.to_string_lossy()))
        }
        _ => None,
    });
    let message = state.map(install_state_message).unwrap_or_else(|| {
        "Check the Runtime-resolved destination before adding this skill. Existing folders are never overwritten.".to_owned()
    });
    InstallDialogDisplay {
        sources,
        selected,
        busy: view.busy,
        checking,
        ready,
        installing,
        installed,
        target,
        message,
    }
}

fn render_install_trigger(display: &InstallDialogDisplay, candidate_key: &str) -> Button {
    let label = if display.ready {
        "Review add"
    } else if display.installing {
        "Adding…"
    } else if display.installed {
        "Added"
    } else if display.checking {
        "Checking…"
    } else if display.busy {
        "Working…"
    } else {
        "Add"
    };
    Button::new(format!("add-github-skill-{candidate_key}"))
        .label(label)
        .outline()
        .small()
        .disabled(display.busy || display.installing || display.installed)
}

fn render_install_content(
    content: DialogContent,
    display: InstallDialogDisplay,
    candidate: GitHubSkillCandidate,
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
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "{}/{} · {} · {}",
                        safe_text(&candidate.repository.owner),
                        safe_text(&candidate.repository.repo),
                        safe_text(&candidate.skill_path),
                        candidate.commit_sha.chars().take(12).collect::<String>()
                    )),
            )
            .child(div().h(px(1.)).bg(theme.border))
            .child(div().child("Add to"))
            .child(render_destination_picker(
                display.sources.clone(),
                display.selected.as_ref().map(|source| source.id.clone()),
                candidate.clone(),
                weak,
                display.busy,
            ))
            .when_some(display.target, |content, path| {
                content.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("Destination: {path}")),
                )
            })
            .when(display.sources.is_empty(), |content| {
                content.child(
                    div()
                        .text_color(theme.status_waiting)
                        .child("No User or current project Skills folders are registered. Add a folder in Skills settings first."),
                )
            })
            .child(div().text_color(theme.text_muted).child(display.message)),
    )
}

fn render_install_footer(display: &InstallDialogDisplay, candidate_key: &str) -> DialogFooter {
    let action_label = if display.ready {
        "Add skill"
    } else {
        "Check destination"
    };
    let action_enabled =
        !display.busy && !display.installing && !display.installed && !display.sources.is_empty();
    DialogFooter::new()
        .child(DialogClose::new().trigger(|button| button.label("Cancel")))
        .child(
            DialogAction::new().child(
                Button::new(format!("confirm-add-github-skill-{candidate_key}"))
                    .label(action_label)
                    .disabled(!action_enabled),
            ),
        )
}

fn render_destination_picker(
    sources: Vec<SkillSourceView>,
    selected_id: Option<hull_runtime::skills::SkillSourceId>,
    candidate: GitHubSkillCandidate,
    weak: WeakEntity<DiscoverSkillsView>,
    busy: bool,
) -> AnyElement {
    let selected = sources
        .iter()
        .find(|source| Some(&source.id) == selected_id.as_ref());
    let label = selected.map_or_else(|| "No destination".to_owned(), destination_label);
    Button::new("github-skill-destination")
        .label(label)
        .outline()
        .w_full()
        .disabled(sources.is_empty() || busy)
        .dropdown_menu(move |menu, _, _| {
            sources.iter().cloned().fold(menu, |menu, source| {
                let candidate = candidate.clone();
                let weak = weak.clone();
                menu.item(
                    PopupMenuItem::new(destination_label(&source))
                        .disabled(busy)
                        .on_click(move |_, window, app| {
                            weak.update(app, |view, cx| {
                                view.preview_install(candidate.clone(), source.clone(), cx)
                            })
                            .ok();
                            window.close_dialog(app);
                        }),
                )
            })
        })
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
