use super::*;
use hull_core::{NominalScheduledOccurrenceKey, RoutineRevision, Timestamp};

#[tokio::test]
async fn stop_during_routine_payload_verification_prevents_store_submission() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::oneshot;

    let cancellation = CancellationToken::new();
    let (verification_started_tx, verification_started_rx) = oneshot::channel();
    let (resume_verification_tx, resume_verification_rx) = oneshot::channel();
    let verification = async move {
        let _ = verification_started_tx.send(());
        resume_verification_rx.await.unwrap();
        Ok(())
    };
    let submissions = Arc::new(AtomicUsize::new(0));
    let submit_count = Arc::clone(&submissions);
    let mut operation = Box::pin(verify_then_submit_if_not_cancelled(
        &cancellation,
        verification,
        move || async move {
            submit_count.fetch_add(1, Ordering::SeqCst);
            Ok::<_, RuntimeError>(())
        },
    ));

    tokio::select! {
        started = verification_started_rx => assert!(started.is_ok()),
        result = &mut operation => panic!("Store submission must remain behind payload verification: {result:?}"),
    }
    cancellation.cancel();
    resume_verification_tx.send(()).unwrap();

    assert_eq!(operation.await.unwrap(), None);
    assert_eq!(submissions.load(Ordering::SeqCst), 0);
}

#[test]
fn missed_ticks_coalesce_exact_ranges_and_keep_paused_ticks_explicit() {
    let routine = RoutineId::new();
    let revision = RoutineRevision::FIRST;
    let now = Timestamp::now();
    let due = |hours_ago| {
        let at = Timestamp::from_utc(now.as_utc() - chrono::Duration::hours(hours_ago));
        DueNominal {
            due: NextDue {
                nominal: NominalScheduledOccurrenceKey::OneOff {
                    routine,
                    revision,
                    at,
                },
                resolved_at: Some(at),
            },
            resolution: OccurrenceResolution::Resolved {
                scheduled_for: at,
                offset_seconds: 0,
            },
            paused: hours_ago == 2,
        }
    };
    let missed = vec![due(4), due(3), due(2), due(1)];
    let anchor = OccurrenceId::new();
    let mut history = Vec::new();

    append_catch_up_history(
        &missed,
        anchor,
        Some(Timestamp::from_utc(
            now.as_utc() - chrono::Duration::hours(24),
        )),
        now,
        &mut history,
    );

    assert_eq!(history.len(), 3);
    assert!(matches!(
        &history[0].occurrence.disposition,
        OccurrenceDisposition::Coalesced { into, count: 2, .. } if *into == anchor
    ));
    assert!(matches!(
        &history[1].occurrence.disposition,
        OccurrenceDisposition::Skipped {
            reason: SkipReason::RoutinePaused
        }
    ));
    assert!(matches!(
        &history[2].occurrence.disposition,
        OccurrenceDisposition::Coalesced { into, count: 1, .. } if *into == anchor
    ));
    let OccurrenceDisposition::Coalesced { covered, .. } = &history[0].occurrence.disposition
    else {
        unreachable!("the first resolved range is coalesced");
    };
    assert_eq!(covered.first, missed[0].due.nominal);
    assert_eq!(covered.last, missed[1].due.nominal);
}

#[test]
fn authored_instruction_is_readable_from_its_project_scoped_hash_pin() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let instruction = "Review the latest release notes and report risks.";
    let authored = write_routine_input(
        root.path(),
        project,
        vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: instruction.to_owned(),
            }],
        )],
        &RoutineId::new().to_string(),
    )
    .unwrap();

    assert!(
        authored
            .payload
            .path
            .as_str()
            .starts_with(&format!("{project}/routines/"))
    );
    assert_eq!(
        authored.payload.content_hash,
        authored.source_revision.content_hash
    );
    assert_eq!(authored.payload.path, authored.source_revision.path);
    let loaded =
        crate::workflows::read_work_execution_input(root.path(), project, &authored.payload)
            .unwrap();
    assert_eq!(loaded.version, 1);
    assert_eq!(
        loaded.messages[0].content(),
        &[ContentBlock::Text {
            text: instruction.to_owned(),
        }]
    );
}

#[test]
fn interrupted_routine_payload_write_never_publishes_partial_final_artifact() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("routine.json");
    let complete = br#"{"version":1,"messages":[]}"#;

    let interrupted =
        publish_routine_input(root.path(), &destination, complete, |temporary, bytes| {
            temporary.write_all(&bytes[..8])?;
            Err(std::io::Error::other("simulated interrupted write"))
        });
    assert!(interrupted.is_err());
    assert!(!destination.exists());

    publish_routine_input(root.path(), &destination, complete, |temporary, bytes| {
        temporary.write_all(bytes)
    })
    .unwrap();
    assert_eq!(fs::read(destination).unwrap(), complete);
}

#[test]
fn stored_preview_is_revision_pinned_and_preserves_unresolved_time() {
    let mut definition = fixture_definition();
    let due = NextDue {
        nominal: NominalScheduledOccurrenceKey::OneOff {
            routine: definition.id,
            revision: definition.revision,
            at: Timestamp::from_utc(Timestamp::now().as_utc() - chrono::Duration::days(2)),
        },
        resolved_at: None,
    };
    definition.next_due = Some(due.clone());
    assert_eq!(
        preview_projection(definition.clone()),
        RoutineNextRunPreview::Stored {
            routine: definition.id,
            revision: definition.revision,
            due,
        }
    );

    definition.revision = definition.revision.next().unwrap();
    assert_eq!(
        preview_projection(definition),
        RoutineNextRunPreview::Unavailable
    );
}

#[test]
fn missing_projection_is_unavailable_and_disabled_definition_is_not_due() {
    let mut definition = fixture_definition();
    assert_eq!(
        preview_projection(definition.clone()),
        RoutineNextRunPreview::Unavailable
    );
    definition.enabled = false;
    assert_eq!(
        preview_item(Some(RoutineListItem {
            definition,
            deleted_at: None,
            last_run: None,
        })),
        RoutineNextRunPreview::Disabled
    );
    assert_eq!(preview_item(None), RoutineNextRunPreview::Missing);
}

fn fixture_definition() -> RoutineDefinition {
    use hull_core::{
        ArtifactRef, ContentHash, MissedRunPolicy, PinnedRoutineWork, ProjectRelativePath,
        Recurrence, Scope, SeatId, SourceRevision,
    };
    let path = ProjectRelativePath::new("project/routine.json").unwrap();
    RoutineDefinition {
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::new(ProjectId::new(), None, None).unwrap(),
        target: SeatId::new(),
        work: PinnedRoutineWork {
            outcome: "done".into(),
            done_condition: "verified".into(),
            payload: ArtifactRef {
                path: path.clone(),
                content_hash: ContentHash::sha256(b"payload"),
                media_type: Some("application/json".into()),
            },
            source_revision: SourceRevision::new(path, ContentHash::sha256(b"source")),
        },
        recurrence: Recurrence::OneOff {
            at: Timestamp::now(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    }
}
