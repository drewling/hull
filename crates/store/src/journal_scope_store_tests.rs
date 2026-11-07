use super::*;
use hull_core::{AwayIntervalId, AwayPolicyEvent, AwayPolicyRevision, JournalScope};

#[test]
fn owner_global_event_round_trips_in_shared_log_and_is_hidden_from_project_reads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("journal.sqlite3");
    let project = ProjectId::new();
    let store = Store::open(&path).unwrap();
    let project_receipt = store
        .create_project(CommandId::new(), project, "Journal scope test")
        .unwrap();

    let revision = AwayPolicyRevision::new(2).unwrap();
    let interval = AwayIntervalId::new();
    let global_cursor = store
        .with_connection(|connection| {
            let transaction = connection.transaction()?;
            let cursor = append_event_with_scope(
                &transaction,
                JournalScope::OwnerGlobal,
                AggregateId::AwayPolicy,
                revision.get(),
                CommandId::new(),
                Actor::System,
                DomainEvent::AwayPolicyChanged {
                    change: AwayPolicyEvent::AwayStarted {
                        interval,
                        policy_revision: revision,
                    },
                },
            )?;
            transaction.commit()?;
            Ok(cursor)
        })
        .unwrap();
    assert!(global_cursor > project_receipt.last_cursor.unwrap());
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let page = reopened
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].cursor, project_receipt.last_cursor.unwrap());
    assert_eq!(page.next_cursor, project_receipt.last_cursor.unwrap());
    assert!(matches!(&page.events[0].scope, JournalScope::Project(_)));

    reopened
        .with_connection(|connection| {
            let (project_id, payload): (Option<String>, String) = connection.query_row(
                "SELECT project_id,payload FROM events WHERE cursor=?1",
                [i64::try_from(global_cursor.get()).unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            assert_eq!(project_id, None);
            let envelope: EventEnvelope = serde_json::from_str(&payload)?;
            assert_eq!(envelope.cursor, global_cursor);
            assert_eq!(envelope.scope, JournalScope::OwnerGlobal);
            assert_eq!(envelope.actor, Actor::System);
            assert_eq!(envelope.aggregate, AggregateId::AwayPolicy);
            assert_eq!(envelope.aggregate_version, revision.get());
            assert_eq!(
                envelope.event,
                DomainEvent::AwayPolicyChanged {
                    change: AwayPolicyEvent::AwayStarted {
                        interval,
                        policy_revision: revision,
                    },
                }
            );
            Ok(())
        })
        .unwrap();
}
