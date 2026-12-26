use super::{ProjectId, Store, StoreError, parse_id, parse_timestamp, validate_project_exists};
use hull_core::{
    Actor, PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT, ProjectCompletedWorkItem,
    ProjectCompletedWorkPage, Scope, TaskId,
};
use rusqlite::{Transaction, TransactionBehavior, params};

pub(crate) type CompletedWorkRow = (
    i64,
    String,
    i64,
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The `deliveries` common table: results shown in Delivered for project `?1`, ranked so
/// `newest_revision=1` marks the latest revision of each assignment, and one of the requests a
/// single reply answered, which are one handoff. Accepted results show, as do
/// results of work the user requested and work that continues it. A reply goes back to its
/// requester, so it shows once accepted. Dismissal filters apply after this ranking, so clearing
/// a revision never revives its predecessor. Only assignments saved by earlier versions have
/// revisions.
///
/// A request that joined an earlier one from the same requester, then got a turn of its own while
/// that one was still open and only replied, was reporting progress: the earlier result replaces
/// it. A turn that used a tool did work of its own, so its result stays.
pub(crate) const DELIVERIES: &str = "deliveries AS (
     SELECT t.rowid AS task_row, t.id, t.revision AS task_revision, t.accepted_at,
            t.outcome_declared_at, t.mission_id AS mission, t.slice_id AS slice,
            MAX(ROW_NUMBER() OVER (PARTITION BY COALESCE(t.revision_root,t.id)
                    ORDER BY t.rowid DESC,t.outcome_declared_at DESC,t.id DESC),
                ROW_NUMBER() OVER (PARTITION BY COALESCE(t.reply_message_id,t.id)
                    ORDER BY t.rowid DESC,t.outcome_declared_at DESC,t.id DESC)) AS newest_revision
     FROM (SELECT *, rowid, reply_message_id IS NOT NULL
                  AND reply_message_id IS json_extract(input_json,'$[0].id') AS reply
           FROM tasks WHERE project_id=?1 AND state='completed' AND outcome_revision IS NOT NULL) t
     WHERE t.accepted_at IS NOT NULL OR (t.delivery_requested=1 AND NOT t.reply
         AND NOT EXISTS(SELECT 1 FROM transcripts joined
             JOIN runs held ON held.id=joined.run_id
             JOIN tasks later ON later.id=held.task_id
             WHERE joined.message_id=json_extract(t.input_json,'$[0].id')
                 AND held.seat_id=t.owner AND later.id<>t.id AND later.owner=t.owner
                 AND later.requester_seat=t.requester_seat AND later.delivery_requested=1
                 AND later.state='completed' AND later.outcome_declared_at>t.outcome_declared_at
                 AND EXISTS(SELECT 1 FROM runs WHERE task_id=t.id)
                 AND NOT EXISTS(SELECT 1 FROM runs own JOIN transcripts step ON step.run_id=own.id
                     WHERE own.task_id=t.id AND json_extract(step.message_json,'$.role')='tool'))))";

impl Store {
    /// Reads the newest `limit` result previews, newest delivery first, for Project Home.
    ///
    /// Full canonical outcome text and evidence are available through the paged outcome read.
    ///
    /// # Errors
    /// Returns an error if the project is missing or persisted work metadata is malformed.
    pub fn project_completed_work(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectCompletedWorkPage, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let items = load_completed_work_page(&transaction, project, limit)?;
            transaction.commit()?;
            Ok(items)
        })
    }
}

fn load_completed_work_page(
    transaction: &Transaction<'_>,
    project: ProjectId,
    limit: usize,
) -> Result<ProjectCompletedWorkPage, StoreError> {
    // One more than asked says whether there is more to show.
    let lookahead = i64::try_from(limit.saturating_add(1))
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let rows = {
        let mut statement = transaction.prepare(&format!(
            "WITH {DELIVERIES}, visible AS (
             SELECT task_row,MAX(outcome_declared_at) OVER () AS latest
             FROM deliveries WHERE newest_revision=1
               AND NOT EXISTS (SELECT 1 FROM work_dismissals
                               WHERE scope_id=?1 AND work_id=id AND revision=task_revision
                                 AND kind='delivered')
             )
             SELECT tasks.rowid,tasks.id,tasks.revision,tasks.outcome_declared_at,tasks.outcome_revision,
                    octet_length(tasks.outcome_result),tasks.outcome_source_task_id,tasks.outcome_actor_json,latest,
                    tasks.mission_id,tasks.slice_id,tasks.outcome_path_context
             FROM visible JOIN tasks ON tasks.rowid=task_row
             ORDER BY tasks.outcome_declared_at DESC,tasks.id DESC LIMIT ?2",
        ))?;
        statement
            .query_map(params![project.to_string(), lookahead], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut items = rows
        .into_iter()
        .map(|row| parse_completed_work_row(transaction, project, row))
        .collect::<Result<Vec<_>, _>>()?;
    let has_more = items.len() > limit;
    items.truncate(limit);
    Ok(ProjectCompletedWorkPage { items, has_more })
}

pub(crate) fn parse_completed_work_row(
    transaction: &Transaction<'_>,
    project: ProjectId,
    row: CompletedWorkRow,
) -> Result<ProjectCompletedWorkItem, StoreError> {
    let (
        row_id,
        task,
        task_revision,
        delivered_at,
        outcome_revision,
        result_bytes,
        source_task,
        actor,
        latest_delivery,
        mission,
        slice,
        path_context,
    ) = row;
    let scope = Scope::new(
        project,
        mission.as_deref().map(parse_id).transpose()?,
        slice.as_deref().map(parse_id).transpose()?,
    )
    .map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    let task = parse_id::<TaskId>(&task)?;
    let task_revision = u64::try_from(task_revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ))?;
    let (outcome_revision, result_preview, result_preview_has_more) = match outcome_revision {
        Some(revision) => {
            let revision = u64::try_from(revision)
                .ok()
                .filter(|revision| *revision > 0)
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
            let source_task = parse_id::<TaskId>(source_task.as_deref().ok_or(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            )?)?;
            if source_task != task {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
            let (preview, has_more) = read_preview(
                transaction,
                row_id,
                "outcome_result",
                result_bytes.ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?,
                PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT,
            )?;
            (Some(revision), Some(preview), has_more)
        }
        None if source_task.is_none() && result_bytes.is_none() && actor.is_none() => {
            (None, None, false)
        }
        None => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
    };
    let delivered_by = match actor
        .map(|actor| serde_json::from_str::<Actor>(&actor))
        .transpose()?
    {
        Some(Actor::Seat(seat)) => Some(seat),
        Some(Actor::User | Actor::System) | None => None,
    };
    Ok(ProjectCompletedWorkItem {
        scope,
        latest_delivery: parse_timestamp(&latest_delivery)?,
        task,
        task_revision,
        delivered_at: parse_timestamp(&delivered_at)?,
        outcome_revision,
        result_preview,
        result_preview_has_more,
        delivered_by,
        path_context: path_context
            .map(|json| serde_json::from_str(&json))
            .transpose()?,
    })
}

pub(crate) fn read_preview(
    transaction: &Transaction<'_>,
    row_id: i64,
    column: &str,
    total_bytes: i64,
    character_limit: usize,
) -> Result<(String, bool), StoreError> {
    let total_bytes = u64::try_from(total_bytes)
        .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
    // Every UTF-8 character fits in four bytes, even at the preview boundary.
    let length = usize::try_from(total_bytes.min((character_limit * 4) as u64))
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
    let blob = transaction.blob_open(rusqlite::MAIN_DB, "tasks", column, row_id, true)?;
    let mut bytes = vec![0; length];
    blob.read_at_exact(&mut bytes, 0)?;
    let (text, _) = crate::work_outcome::decode_text_page(&bytes, 0, total_bytes)?;
    let preview: String = text
        .split('\0')
        .next()
        .unwrap_or_default()
        .chars()
        .take(character_limit)
        .collect();
    let truncated = u64::try_from(preview.len())
        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?
        < total_bytes;
    Ok((preview, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        add_project, add_seat, begin_run, framed_work, open_store, pending, scalar, sql,
    };
    use hull_core::PROJECT_COMPLETED_WORK_PAGE_SIZE;
    use hull_core::{AttemptId, Message, Role, SeatId};

    #[test]
    fn delivered_shows_requests_and_what_continues_them() {
        let (_directory, store) = open_store();
        let project = add_project(&store);
        let lead = add_seat(&store, project, "Lead");
        let worker = add_seat(&store, project, "Research");
        let mission = hull_core::MissionId::new();
        store
            .create_mission(hull_core::CreateMissionInput {
                project,
                mission,
                name: "Dispatch".into(),
                goal: None,
                done_condition: Some("Done".into()),
            })
            .unwrap();
        let scoped = Scope::new(project, Some(mission), None).unwrap();
        let lead_scope = std::cell::Cell::new(scoped);
        let next_revision = std::cell::Cell::new(None);
        let start = |owner, requester, origin, notice: bool| {
            let task = TaskId::new();
            let message = pending(owner, requester, Some((project, task)), "Research");
            let mut work = framed_work(&store, &message);
            work.title = if notice { "Private check" } else { "Research" }.into();
            if owner == lead && !notice {
                work.scope = lead_scope.get();
            }
            if notice {
                // A notice is born settled.
                store
                    .insert_final_reply_message(&message, Some((&work, origin)), &[])
                    .unwrap();
                // Pre-upgrade synthetic replies used their own message as the settled marker.
                sql(
                    &store,
                    "UPDATE tasks SET reply_message_id=?2 WHERE id=?1",
                    params![task.to_string(), message.id.to_string()],
                );
            } else {
                store
                    .insert_pending_message(&message, Some((&work, origin)))
                    .unwrap();
                // Earlier versions linked a correction to the assignment it revised.
                if let Some(root) = next_revision.take() {
                    sql(
                        &store,
                        "UPDATE tasks SET revision_root=(SELECT COALESCE(revision_root,id)
                         FROM tasks WHERE id=?2) WHERE id=?1",
                        params![task.to_string(), TaskId::to_string(&root)],
                    );
                }
            }
            let target = hull_core::RunTarget::Project { project, task };
            let run = begin_run(&store, target, owner);
            (task, run)
        };
        let request_delivery = |task: TaskId| {
            sql(
                &store,
                "UPDATE tasks SET delivery_requested=1 WHERE id=?1",
                [task.to_string()],
            );
        };
        let deliver = |owner, requester, origin, notice, requested| {
            let (task, run) = start(owner, requester, origin, notice);
            store
                .finish_run_completing_work(
                    run,
                    owner,
                    AttemptId::FIRST,
                    task,
                    "Report".into(),
                    &[],
                    None,
                )
                .unwrap();
            if requested {
                request_delivery(task);
            }
            task
        };
        let request = deliver(lead, SeatId::HULL_LEAD, None, false, true);
        let part = deliver(worker, lead, Some(request), false, false);
        let internal = deliver(worker, lead, None, false, false);
        deliver(worker, SeatId::HULL_LEAD, None, false, false);
        deliver(lead, worker, Some(request), true, false);
        deliver(worker, SeatId::HULL_LEAD, None, true, false);
        let page = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(
            page.items
                .iter()
                .all(|row| row.task == request || row.task == part)
        );
        for _ in 0..PROJECT_COMPLETED_WORK_PAGE_SIZE {
            deliver(worker, SeatId::HULL_LEAD, None, false, true);
        }
        let dismiss = |task: TaskId, dismissed: bool| {
            let revision: i64 = scalar(
                &store,
                "SELECT revision FROM tasks WHERE id=?1",
                [task.to_string()],
            );
            store
                .set_work_dismissals(
                    Some(project),
                    &std::collections::HashSet::from([hull_core::WorkDismissalIdentity {
                        work_id: task.to_string(),
                        revision: u64::try_from(revision).unwrap(),
                    }]),
                    hull_core::WorkDismissalKind::Delivered,
                    dismissed,
                )
                .unwrap();
        };
        let page = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        assert!(!page.items.iter().any(|item| item.task == request));
        assert!(page.has_more);
        let more = store
            .project_completed_work(project, 2 * PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        assert!(more.items.iter().any(|item| item.task == request));
        dismiss(request, true);
        assert!(
            store
                .work_snapshot(project, internal, 1)
                .unwrap()
                .completion
                .is_some()
        );

        let (assignment, run) = start(lead, SeatId::HULL_LEAD, None, false);
        store
            .finish_run(run, hull_core::RunState::Completed, lead, None)
            .unwrap();
        // Work that continues the open request stays visible; a reply also takes its label.
        request_delivery(assignment);
        let continuation = deliver(lead, worker, Some(assignment), false, false);
        let reply = deliver(lead, worker, Some(assignment), true, false);
        let page = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        assert!(page.items.iter().any(|item| item.task == continuation));
        assert!(!page.items.iter().any(|item| item.task == reply));

        let slice = hull_core::SliceId::new();
        store
            .create_slice(hull_core::CreateSliceInput {
                parent: scoped,
                slice,
                name: "Reorder list".into(),
            })
            .unwrap();
        let list = Scope::new(project, Some(mission), Some(slice)).unwrap();
        lead_scope.set(list);
        let original = deliver(lead, SeatId::HULL_LEAD, None, false, true);
        store.accept_task(original, Actor::User).unwrap();
        let independent = deliver(lead, SeatId::HULL_LEAD, None, false, true);
        next_revision.set(Some(original));
        let update = deliver(lead, SeatId::HULL_LEAD, None, false, true);
        sql(
            &store,
            "UPDATE tasks SET outcome_declared_at='9999-01-01T00:00:00Z' WHERE id=?1",
            params![original.to_string()],
        );
        deliver(lead, SeatId::HULL_LEAD, None, false, false);
        let page = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        let mut cards = page.items.iter().filter(|item| item.scope == list);
        let card = cards.next().unwrap();
        assert_eq!(card.task, update);
        assert_eq!(cards.next().unwrap().task, independent);
        assert!(cards.next().is_none());
        dismiss(update, true);
        assert!(
            store
                .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
                .unwrap()
                .items
                .iter()
                .filter(|item| item.scope == list)
                .all(|item| item.task == independent)
        );
        dismiss(update, false);
        sql(
            &store,
            "UPDATE tasks SET slice_id=NULL WHERE id=?1",
            params![update.to_string()],
        );
        let page = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        assert!(!page.items.iter().any(|item| item.task == original));
        sql(
            &store,
            "UPDATE tasks SET slice_id=?1 WHERE id=?2",
            params![slice.to_string(), update.to_string()],
        );
        let through = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap()
            .items[0]
            .latest_delivery;
        store.dismiss_delivered_through(project, through).unwrap();
        assert!(
            store
                .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
                .unwrap()
                .items
                .is_empty()
        );
        let (first_request, run) = start(lead, SeatId::HULL_LEAD, None, false);
        store
            .finish_run(run, hull_core::RunState::Completed, lead, None)
            .unwrap();
        let first_reply = deliver(lead, worker, Some(first_request), true, false);
        next_revision.set(Some(first_request));
        let (second_request, run) = start(lead, SeatId::HULL_LEAD, None, false);
        store
            .finish_run(run, hull_core::RunState::Completed, lead, None)
            .unwrap();
        let second_reply = deliver(lead, worker, Some(second_request), true, false);
        // Results through `through` are dismissed, so older ones cannot push these off.
        let replies_shown = || {
            let page = store
                .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
                .unwrap();
            [first_reply, second_reply]
                .map(|reply| page.items.iter().any(|item| item.task == reply))
        };
        // A reply reaches Delivered only once the user accepts it, and dismissing it revives
        // no earlier reply.
        assert_eq!(replies_shown(), [false, false]);
        store.accept_task(second_reply, Actor::User).unwrap();
        assert_eq!(replies_shown(), [false, true]);
        dismiss(second_reply, true);
        assert_eq!(replies_shown(), [false, false]);

        let accepted_legacy = deliver(worker, SeatId::HULL_LEAD, None, false, false);
        store.accept_task(accepted_legacy, Actor::User).unwrap();
        let typed = TaskId::new();
        store
            .create_user_requested_work(hull_core::CreateWorkInput {
                task: typed,
                scope: Scope::of_project(project),
                title: "Work".into(),
                outcome: "Work".into(),
                done_condition: Some("Done".into()),
                owner: lead,
                input: vec![Message::from_text(Role::User, "Do work")],
            })
            .unwrap();
        let run = begin_run(
            &store,
            hull_core::RunTarget::Project {
                project,
                task: typed,
            },
            lead,
        );
        store
            .finish_run_completing_work(
                run,
                lead,
                AttemptId::FIRST,
                typed,
                "done".into(),
                &[],
                None,
            )
            .unwrap();
        let page = store
            .project_completed_work(project, PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .unwrap();
        for task in [accepted_legacy, typed] {
            assert!(page.items.iter().any(|item| item.task == task));
        }
    }
}
