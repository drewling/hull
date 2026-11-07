use super::*;

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One restart-safe workflow proves forgetting a source purges dependent content before rebuild."
)]
fn forgetting_a_source_purges_dependent_content_before_restart_safe_rebuild() {
    let (_directory, database, model, scope, forgotten_source, forgotten_episode, replacement_id) = {
        let fixture = fixture();
        let expected_state = enable_learning(&fixture);
        let first_source = source(&fixture, ModelSourceId::new());
        let first_evidence = episode(&fixture, &first_source, "lineage-first-evidence");
        record(
            &fixture,
            expected_state,
            first_source.clone(),
            first_evidence.clone(),
            CommandId::new(),
        );
        let state_after_evidence = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap()
            .state_revision;
        let first = revision(
            &fixture,
            first_evidence.id(),
            1,
            completed_generation(&fixture),
            1,
            None,
            state_after_evidence,
        );
        fixture
            .store
            .replace_user_model(ReplaceUserModelInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                fence: None,
                revision: first,
            })
            .unwrap();

        let before_removal = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap();
        fixture
            .store
            .remove_model_source(RemoveModelSourceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                model: fixture.model,
                scope: fixture.scope.clone(),
                expected_state: before_removal.state_revision,
                source: first_source.id(),
            })
            .unwrap();
        let after_removal = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap();
        assert!(after_removal.active_revision.is_none());
        let forgotten_page = fixture
            .store
            .evidence_page(fixture.model, fixture.scope.clone(), None, 10, 16 * 1024)
            .unwrap();
        assert_eq!(forgotten_page.episodes, []);

        let replacement_source = source(&fixture, ModelSourceId::new());
        let replacement_evidence = episode(&fixture, &replacement_source, "lineage-next-evidence");
        record(
            &fixture,
            after_removal.state_revision,
            replacement_source,
            replacement_evidence.clone(),
            CommandId::new(),
        );
        let before_replacement = fixture
            .store
            .user_model_snapshot(fixture.model, fixture.scope.clone())
            .unwrap();
        let replacement = revision(
            &fixture,
            replacement_evidence.id(),
            before_replacement.evidence_cursor.get(),
            completed_generation(&fixture),
            1,
            None,
            before_replacement.state_revision,
        );
        let replacement_id = replacement.id();
        fixture
            .store
            .replace_user_model(ReplaceUserModelInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                fence: None,
                revision: replacement,
            })
            .unwrap();

        (
            fixture.directory,
            fixture.database,
            fixture.model,
            fixture.scope,
            first_source.id(),
            first_evidence.id(),
            replacement_id,
        )
    };
    let reopened_store = Store::open(database).unwrap();
    let reopened = reopened_store
        .user_model_snapshot(model, scope.clone())
        .unwrap();
    let active = reopened
        .active_revision
        .expect("replacement is active after reopen");
    assert_eq!(active.id(), replacement_id);
    assert_eq!(active.previous(), None);
    assert_eq!(active.revision().get(), 1);
    let reopened_page = reopened_store
        .evidence_page(model, scope.clone(), None, 10, 16 * 1024)
        .unwrap();
    assert_eq!(reopened_page.episodes.len(), 1);
    assert_ne!(reopened_page.episodes[0].id(), forgotten_episode);
    let source_page = reopened_store
        .model_sources_page(model, scope, None, 10)
        .unwrap();
    let forgotten_source = source_page
        .sources
        .iter()
        .find(|source| source.id() == forgotten_source)
        .expect("forgetting retains a non-content source tombstone");
    assert_eq!(forgotten_source.status(), SourceStatus::Removed);
}
