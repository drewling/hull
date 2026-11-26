use super::*;
use crate::view_model::{CaptureState, fixture_snapshot};
use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

fn result(id: &str, label: &str, detail: &str, available: bool) -> PaletteResult {
    PaletteResult::new(
        PaletteResultId::Seat(hull_core::SeatId::from_uuid(uuid::Uuid::from_u128(
            id.bytes()
                .fold(0_u128, |value, byte| value * 256 + u128::from(byte)),
        ))),
        "Test",
        label.to_owned(),
        detail.to_owned(),
        &[],
        None,
        if available {
            Availability::Available
        } else {
            Availability::Unavailable("Unavailable in this fixture".to_owned())
        },
    )
}
#[test]
fn skipped_definition_details_preserve_stored_paths_reasons_and_order() {
    use hull_runtime::commands::{CommandDiagnostic, CommandDiagnosticKind};

    let diagnostics = [
        CommandDiagnostic {
            source: ".agents/commands/Bad.md".into(),
            message: "filename must be lowercase".to_owned(),
            kind: CommandDiagnosticKind::Definition,
        },
        CommandDiagnostic {
            source: ".claude/skills/duplicate/SKILL.md".into(),
            message: "shadowed by a higher-priority definition".to_owned(),
            kind: CommandDiagnosticKind::Definition,
        },
        CommandDiagnostic {
            source: "project/.agents".into(),
            message: "some files could not be scanned".to_owned(),
            kind: CommandDiagnosticKind::IncompleteDiscovery,
        },
    ];
    let mut results = Vec::new();

    append_prompt_command_diagnostics(&mut results, &diagnostics);

    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].diagnostic_details,
        [
            PaletteDiagnosticDetail {
                path: ".agents/commands/Bad.md".to_owned(),
                reason: "filename must be lowercase".to_owned(),
            },
            PaletteDiagnosticDetail {
                path: ".claude/skills/duplicate/SKILL.md".to_owned(),
                reason: "shadowed by a higher-priority definition".to_owned(),
            },
        ]
    );
}

#[test]
fn fuzzy_search_is_case_insensitive_and_filters_nonmatches() {
    let items = vec![
        result("gapped", "Go to seats", "Open seat roster", true),
        result("prefix", "Seats", "Go to seat roster", true),
        result("miss", "Inbox", "Decision queue", true),
    ];

    let ranked = rank_results(&items, "seat");

    assert_eq!(ranked.len(), 2);
}

#[test]
fn search_requires_each_word_to_match_label_detail_or_keywords() {
    let mut item = result("one", "Open folder", "Selected seat", true);
    item.keywords = vec!["agent".to_owned(), "handoff".to_owned()];

    assert_eq!(rank_results(&[item.clone()], "open handoff").len(), 1);
    assert_eq!(rank_results(&[item], "open nonexistent").as_slice(), &[]);
}

#[test]
fn prompt_commands_show_source_description_and_accept_slash_arguments() {
    let mut results = Vec::new();
    append_prompt_commands(
        &mut results,
        &[
            CommandEntry {
                name: "review".to_owned(),
                description: "Review the current change".to_owned(),
                source: Some(".agents/commands/review.md".into()),
                kind: CommandKind::Custom,
                scope: Some(CommandScope::Project),
                shadowed_sources: vec![".claude/commands/review.md".into()],
            },
            CommandEntry {
                name: "help".to_owned(),
                description: "Show available commands".to_owned(),
                source: None,
                kind: CommandKind::BuiltIn,
                scope: None,
                shadowed_sources: Vec::new(),
            },
        ],
    );

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].label, "/review");
    assert_eq!(results[0].group, "Commands and skills");
    assert!(results[0].detail.contains("Project command"));
    assert!(results[0].detail.contains("Review the current change"));
    assert!(results[0].detail.contains("Also defined in 1 other place"));
    assert_eq!(rank_results(&results, "/review current diff").len(), 1);
}

#[test]
fn fixture_registry_uses_stable_seat_ids_and_current_command_shortcuts() {
    let snapshot = fixture_snapshot(CaptureState::Populated);
    let results = app_palette_results(&snapshot, None);
    let seat = results
        .iter()
        .find(|item| item.label == "impl")
        .expect("fixture seat should be searchable");
    assert_eq!(
        seat.id,
        PaletteResultId::Seat(hull_core::SeatId::from_uuid(uuid::Uuid::from_u128(5)))
    );

    assert!(
        !results
            .iter()
            .any(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat))
    );
    assert!(results.iter().all(|item| {
        item.shortcut.is_none()
            || matches!(
                &item.id,
                PaletteResultId::Command(
                    PaletteCommandId::ToggleSidebar
                        | PaletteCommandId::OpenProject
                        | PaletteCommandId::OpenProjectSwitcher
                        | PaletteCommandId::NewWork
                        | PaletteCommandId::OpenInbox
                        | PaletteCommandId::OpenSettings
                        | PaletteCommandId::OpenShortcuts
                )
            )
    }));
}

#[test]
fn palette_shows_remapped_and_unbound_shortcuts() {
    let directory = tempfile::tempdir().unwrap();
    let mut keymap = crate::keymap::KeymapState::with_path(directory.path().join("keymap.json"));
    keymap
        .set(ActionId::OpenInbox, Some("secondary-shift-9".to_owned()))
        .unwrap();
    keymap.set(ActionId::OpenSettings, None).unwrap();
    let mut results = app_palette_results(&fixture_snapshot(CaptureState::Populated), None);
    apply_keymap_shortcuts(&mut results, &keymap);
    let shortcut = |command| {
        results
            .iter()
            .find(|result| result.id == PaletteResultId::Command(command))
            .and_then(|result| result.shortcut.as_deref())
    };
    assert_eq!(
        shortcut(PaletteCommandId::OpenInbox),
        Some("secondary-shift-9")
    );
    assert_eq!(shortcut(PaletteCommandId::OpenSettings), None);
    keymap
        .set(ActionId::OpenSettings, Some("secondary-shift-8".to_owned()))
        .unwrap();
    apply_keymap_shortcuts(&mut results, &keymap);
    assert!(results.iter().any(|result| {
        result.id == PaletteResultId::Command(PaletteCommandId::OpenShortcuts)
            && result.shortcut.is_none()
    }));
}

#[test]
fn fresh_store_keeps_open_folder_first_and_explains_project_bound_commands() {
    const REASON: &str = "Open a project folder first.";

    let results = app_palette_results(&fixture_snapshot(CaptureState::NoProject), None);
    let open_folder = results
        .iter()
        .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
        .expect("Open folder remains registered without a project");
    assert_eq!(open_folder.label, "Open project folder");
    assert_eq!(open_folder.availability, Availability::Available);

    for command in [
        PaletteCommandId::OpenRoutines,
        PaletteCommandId::NextSeatNeedingYou,
        PaletteCommandId::FocusSeatList,
        PaletteCommandId::OpenSelectedSeat,
        PaletteCommandId::StopWork,
    ] {
        let item = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(command))
            .unwrap_or_else(|| panic!("{command:?} remains discoverable without a project"));
        assert_eq!(item.detail, REASON, "{command:?} detail");
        assert_eq!(
            item.availability,
            Availability::Unavailable(REASON.to_owned()),
            "{command:?} availability"
        );
    }

    let empty = visible_results(&results, "", &[]);
    assert_eq!(empty.first().map(|item| &item.id), Some(&open_folder.id));
    assert!(
        empty
            .first()
            .is_some_and(|item| item.availability.is_available())
    );

    for query in ["folder", "open", "project", "new"] {
        let visible = visible_results(&results, query, &[]);
        assert!(
            visible.iter().any(|item| item.id == open_folder.id),
            "Open folder matches {query:?}"
        );
    }
}

#[test]
fn empty_palette_shows_core_navigation_with_or_without_a_project() {
    for state in [CaptureState::NoProject, CaptureState::Populated] {
        let results = app_palette_results(&fixture_snapshot(state), None);
        let visible = visible_results(&results, "", &[]);
        let ids = visible.iter().map(|item| &item.id).collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                &PaletteResultId::Command(PaletteCommandId::OpenProject),
                &PaletteResultId::Command(PaletteCommandId::OpenInbox),
                &PaletteResultId::Command(PaletteCommandId::OpenSettings),
                &PaletteResultId::Command(PaletteCommandId::ToggleSidebar),
            ]
        );
    }
}

#[test]
fn lead_chat_action_is_available_without_a_project() {
    let results = app_palette_results(&fixture_snapshot(CaptureState::NoProject), None);
    let lead = results
        .iter()
        .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::NewWork))
        .expect("lead chat action");
    assert_eq!(lead.label, "Open lead chat");
    assert_eq!(lead.detail, "Message Hull");
    assert_eq!(lead.availability, Availability::Available);
    assert_eq!(lead.shortcut.as_deref(), keymap::chord(ActionId::NewWork));
}

#[test]
fn no_match_search_has_no_results_and_an_empty_query_lists_them_again() {
    let items = vec![result("seat", "Open folder", "Selected project", true)];

    assert!(visible_results(&items, "x", &[]).is_empty());
    assert_eq!(visible_results(&items, "", &[]).len(), 1);
}

#[test]
fn open_folder_palette_action_is_executable() {
    let items = app_palette_results(&fixture_snapshot(CaptureState::Populated), None);

    let visible = visible_results(&items, "folder", &[]);
    let open_project = visible
        .iter()
        .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
        .expect("Open folder remains discoverable");
    assert_eq!(open_project.label, "Open project folder");
    assert_eq!(open_project.availability, Availability::Available);
}

#[test]
fn empty_palette_surfaces_running_seats_and_selected_seat_actions() {
    let snapshot = fixture_snapshot(CaptureState::Populated);
    let selected_id = snapshot.seats[0].seat;

    let items = app_palette_results(&snapshot, None);
    let visible = visible_results(&items, "", std::slice::from_ref(&selected_id));
    assert!(
        visible
            .iter()
            .any(|item| { item.id == PaletteResultId::Seat(selected_id) && item.group == "Seats" })
    );

    let selected = app_palette_results(&snapshot, Some(selected_id));
    let open = selected
        .iter()
        .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat))
        .expect("Open selected seat stays discoverable");
    assert_eq!(open.availability, Availability::Available);
    assert_eq!(open.detail, snapshot.seats[0].display_name);
}
