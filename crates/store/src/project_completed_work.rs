use super::{ProjectId, Store, StoreError, parse_id, parse_timestamp, validate_project_exists};
use hull_core::{
    Actor, PROJECT_COMPLETED_WORK_PAGE_SIZE, PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT,
    ProjectCompletedWorkItem, ProjectCompletedWorkPage, Scope, SeatId, TaskId,
};
use rusqlite::{Transaction, TransactionBehavior, params};

type CompletedWorkRow = (
    i64,
    i64,
    String,
    i64,
    i64,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

impl Store {
    /// Reads bounded result previews first, then accepted completed tasks for Project Home.
    ///
    /// Full canonical outcome text and evidence are available through the paged outcome read.
    ///
    /// # Errors
    /// Returns an error if the project is missing or persisted work metadata is malformed.
    pub fn project_completed_work(
        &self,
        scope: Scope,
        offset: usize,
        cleared: &hull_core::ClearedResults,
    ) -> Result<ProjectCompletedWorkPage, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, scope.project())?;
            let items = load_completed_work_page(&transaction, scope, offset, cleared)?;
            transaction.commit()?;
            Ok(items)
        })
    }
}

fn load_completed_work_page(
    transaction: &Transaction<'_>,
    scope: Scope,
    offset: usize,
    cleared: &hull_core::ClearedResults,
) -> Result<ProjectCompletedWorkPage, StoreError> {
    let rows = {
        let mut statement = transaction.prepare(
            "WITH deliveries AS (
             -- A reply can finish the owner's open request from Hull chat. Keep the result on
             -- the reply, but display it under the request's title and scope. Any task that
             -- continues that request qualifies for delivery too.
             SELECT t.rowid AS task_row, t.id, t.accepted_at, t.outcome_declared_at,
                    label.rowid AS title_row, label.mission_id AS mission, label.slice_id AS slice,
                    -- Rank public results before dismissal so clearing a revision never
                    -- revives its predecessor.
                    -- The latest revision of an assignment replaces the earlier ones.
                    ROW_NUMBER() OVER (PARTITION BY COALESCE(label.revision_root,label.id)
                        ORDER BY label.rowid DESC,t.outcome_declared_at DESC,t.id DESC) AS newest_revision,
                    CASE WHEN ?6 IS NULL THEN label.mission_id ELSE label.slice_id END AS summary_scope
             FROM (SELECT *, rowid, reply_message_id IS NOT NULL
                          AND reply_message_id IS json_extract(input_json,'$[0].id') AS reply
                   FROM tasks WHERE project_id=?1 AND state='completed' AND outcome_revision IS NOT NULL) t
             JOIN tasks label ON label.rowid=t.rowid
             WHERE (t.accepted_at IS NOT NULL OR (
                   (t.delivery_requested=1 OR EXISTS(
                       WITH RECURSIVE lineage(id, origin_task) AS (
                           SELECT parent.id, parent.origin_task FROM tasks parent
                            WHERE parent.id=t.origin_task
                           UNION ALL
                           SELECT parent.id, parent.origin_task FROM tasks parent
                            JOIN lineage ON lineage.origin_task=parent.id
                       )
                       SELECT 1 FROM lineage JOIN tasks request ON request.id=lineage.id
                        WHERE request.delivery_requested=1
                   )) AND NOT t.reply
               ))
             ), visible AS (
             SELECT task_row,title_row,mission,slice,summary_scope,MAX(outcome_declared_at) OVER () AS latest,
                    ROW_NUMBER() OVER (ORDER BY accepted_at IS NOT NULL,outcome_declared_at DESC,id DESC) AS position,
                    ROW_NUMBER() OVER (PARTITION BY summary_scope
                        ORDER BY accepted_at IS NOT NULL,outcome_declared_at DESC,id DESC) AS in_scope
             FROM deliveries WHERE newest_revision=1
               AND (?6 IS NULL OR mission=?6) AND (?7 IS NULL OR slice=?7)
               AND (?4 IS NULL OR outcome_declared_at > ?4)
               AND id NOT IN (SELECT value FROM json_each(?5))
             )
             SELECT tasks.rowid,tasks.id,tasks.revision,octet_length(label.title),tasks.accepted_at,tasks.outcome_revision,
                    octet_length(tasks.outcome_result),tasks.outcome_source_task_id,tasks.outcome_actor_json,latest,mission,slice,
                    position > ?3 AND position <= ?3 + ?2 AS on_page,
                    ?7 IS NULL AND summary_scope IS NOT NULL AND in_scope=1 AS summary,
                    title_row, slices.name, tasks.outcome_path_context
             FROM visible JOIN tasks ON tasks.rowid=task_row JOIN tasks label ON label.rowid=title_row
             LEFT JOIN slices ON slices.id=visible.slice
             WHERE on_page OR summary ORDER BY position",
        )?;
        statement
            .query_map(
                params![
                    scope.project().to_string(),
                    i64::try_from(PROJECT_COMPLETED_WORK_PAGE_SIZE + 1)
                        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
                    i64::try_from(offset)
                        .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
                    cleared.through.map(|t| t.to_string()),
                    serde_json::json!(&cleared.tasks).to_string(),
                    scope.mission().map(|id| id.to_string()),
                    scope.slice().map(|id| id.to_string()),
                ],
                |row| {
                    Ok((
                        row.get::<_, bool>(12)?,
                        row.get::<_, bool>(13)?,
                        (
                            row.get(0)?,
                            row.get(14)?,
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
                            row.get(15)?,
                            row.get(16)?,
                        ),
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut items = Vec::new();
    let mut summaries = Vec::new();
    for (on_page, summary, row) in rows {
        let item = parse_completed_work_row(transaction, scope.project(), row)?;
        if summary {
            summaries.push((item.scope, item.title.clone()));
        }
        if on_page {
            items.push(item);
        }
    }
    let next_offset = (items.len() > PROJECT_COMPLETED_WORK_PAGE_SIZE)
        .then(|| offset.saturating_add(PROJECT_COMPLETED_WORK_PAGE_SIZE));
    items.truncate(PROJECT_COMPLETED_WORK_PAGE_SIZE);
    Ok(ProjectCompletedWorkPage {
        items,
        next_offset,
        summaries,
    })
}

fn parse_completed_work_row(
    transaction: &Transaction<'_>,
    project: ProjectId,
    row: CompletedWorkRow,
) -> Result<ProjectCompletedWorkItem, StoreError> {
    let (
        row_id,
        title_row,
        task,
        task_revision,
        title_bytes,
        accepted_at,
        outcome_revision,
        result_bytes,
        source_task,
        actor,
        latest_delivery,
        mission,
        slice,
        slice_name,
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
    let limit = PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT;
    let (title, title_truncated) = match slice_name {
        Some(name) => (name, false),
        None => read_preview(transaction, title_row, "title", title_bytes, limit)?,
    };
    let accepted_at = accepted_at
        .map(|value| parse_timestamp(&value))
        .transpose()?;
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
                limit,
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
        title,
        title_truncated,
        accepted_at,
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
    use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId};

    #[test]
    fn delivered_shows_requests_and_what_continues_them() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(project, "Report", root.path())
            .unwrap();
        let lead = SeatId::new();
        let worker = SeatId::new();
        store.create_seat(project, lead, "Lead", "lead").unwrap();
        store
            .create_seat(project, worker, "Research", "research")
            .unwrap();
        let mission = hull_core::MissionId::new();
        store
            .create_mission(hull_core::CreateMissionInput {
                project,
                mission,
                name: "Dispatch".into(),
                goal: None,
                done_condition: None,
            })
            .unwrap();
        let scoped = Scope::new(project, Some(mission), None).unwrap();
        let lead_scope = std::cell::Cell::new(scoped);
        let next_revision = std::cell::Cell::new(None);
        let foreign_task = std::cell::Cell::new(None);
        let hull_run = RunId::new();
        store
            .begin_run(&hull_core::NewRun {
                id: hull_run,
                target: hull_core::RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        let start = |owner, requester, origin, notice: bool| {
            let task = TaskId::new();
            let message = crate::PendingMessage {
                id: MessageId::new(),
                seat: owner,
                work: Some((project, task)),
                from_seat: requester,
                text: "Research".into(),
                display_text: None,
                created_at: hull_core::Timestamp::now(),
                user_message: None,
            };
            let (text, sender) = store
                .with_connection(|connection| {
                    crate::pending_messages::framed_pending_text(
                        &connection.unchecked_transaction()?,
                        &message,
                    )
                })
                .unwrap();
            let work = hull_core::CreateWorkInput {
                task,
                scope: if owner == lead && !notice {
                    lead_scope.get()
                } else {
                    Scope::of_project(project)
                },
                title: if notice { "Private check" } else { "Research" }.into(),
                outcome: "Research".into(),
                done_condition: Some("Reported".into()),
                owner,
                input: vec![
                    Message::new(message.id, Role::User, vec![ContentBlock::Text { text }])
                        .with_sender_label(sender),
                ],
            };
            if notice {
                // A notice is born settled.
                store
                    .insert_final_reply_message(&message, Some((&work, origin)), &[])
                    .unwrap();
                // Pre-upgrade synthetic replies used their own message as the settled marker.
                store
                    .with_connection(|connection| {
                        connection.execute(
                            "UPDATE tasks SET reply_message_id=?2 WHERE id=?1",
                            params![task.to_string(), message.id.to_string()],
                        )?;
                        Ok(())
                    })
                    .unwrap();
            } else if let Some(revises) = next_revision.take() {
                let revise = |task| {
                    store.insert_pending_message_for_run(
                        &message,
                        Some((&work, origin)),
                        (hull_run, None),
                        false,
                        Some(task),
                    )
                };
                // Only the seat that asked for a task can revise it.
                if let Some(foreign) = foreign_task.take() {
                    assert!(matches!(
                        revise(foreign),
                        Err(StoreError::Work(crate::WorkErrorKind::RevisionNotFound))
                    ));
                }
                revise(revises).unwrap();
            } else {
                store
                    .insert_pending_message(&message, Some((&work, origin)))
                    .unwrap();
            }
            let run = RunId::new();
            store
                .begin_run(&hull_core::NewRun {
                    id: run,
                    target: hull_core::RunTarget::Project { project, task },
                    seat: owner,
                    route_id: "route".into(),
                    model: "model".into(),
                })
                .unwrap();
            (task, run)
        };
        let deliver =
            |owner, requester, origin, notice, audience: Option<hull_core::WorkOutcomeAudience>| {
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
                // Completions saved before audiences were retired keep theirs.
                store
                    .with_connection(|connection| {
                        connection.execute(
                            "UPDATE tasks SET outcome_audience=?2 WHERE id=?1",
                            params![
                                task.to_string(),
                                audience.map(hull_core::WorkOutcomeAudience::as_str)
                            ],
                        )?;
                        Ok(())
                    })
                    .unwrap();
                task
            };
        use hull_core::WorkOutcomeAudience::{Team, User};
        let request = deliver(lead, SeatId::HULL_LEAD, None, false, None);
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE tasks SET delivery_requested=1 WHERE id=?1",
                    [request.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        let part = deliver(worker, lead, Some(request), false, Some(User));
        foreign_task.set(Some(part));
        let internal = deliver(worker, lead, Some(request), false, None);
        deliver(worker, SeatId::HULL_LEAD, None, false, Some(Team));
        deliver(lead, worker, Some(request), true, Some(User));
        deliver(worker, SeatId::HULL_LEAD, None, true, None);
        let page = store
            .project_completed_work(Scope::of_project(project), 0, &Default::default())
            .unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(
            page.items
                .iter()
                .all(|row| row.task == request || row.task == part)
        );
        for _ in 0..PROJECT_COMPLETED_WORK_PAGE_SIZE {
            deliver(worker, SeatId::HULL_LEAD, None, false, None);
        }
        let home = Scope::of_project(project);
        let page = store
            .project_completed_work(home, 0, &Default::default())
            .unwrap();
        assert!(!page.items.iter().any(|item| item.task == request));
        assert_eq!(page.summaries, [(scoped, "Research".into())]);
        let next = store
            .project_completed_work(home, page.next_offset.unwrap(), &Default::default())
            .unwrap();
        assert_eq!(next.summaries, page.summaries);
        assert!(next.items.iter().any(|item| item.task == request));
        let cleared = hull_core::ClearedResults {
            tasks: vec![request],
            through: None,
        };
        assert!(
            store
                .project_completed_work(home, 0, &cleared)
                .unwrap()
                .summaries
                .is_empty()
        );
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
        let continuation = deliver(lead, worker, Some(assignment), false, None);
        let reply = deliver(lead, worker, Some(assignment), true, Some(User));
        let mission_page = store.project_completed_work(scoped, 0, &cleared).unwrap();
        assert_eq!(mission_page.items.len(), 2);
        assert!(
            mission_page
                .items
                .iter()
                .any(|item| item.task == continuation)
        );
        let reply = mission_page
            .items
            .iter()
            .find(|item| item.task == reply)
            .unwrap();
        assert_eq!(reply.title, "Research");
        assert_eq!(reply.scope, scoped);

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
        let original = deliver(lead, SeatId::HULL_LEAD, None, false, Some(User));
        store.accept_task(original, Actor::User).unwrap();
        let independent = deliver(lead, SeatId::HULL_LEAD, None, false, Some(User));
        next_revision.set(Some(original));
        lead_scope.set(Scope::of_project(project));
        let update = deliver(lead, SeatId::HULL_LEAD, None, false, Some(User));
        lead_scope.set(list);
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE tasks SET outcome_declared_at='9999-01-01T00:00:00Z' WHERE id=?1",
                    params![original.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        deliver(lead, SeatId::HULL_LEAD, None, false, Some(Team));
        for scope in [home, scoped, list] {
            let page = store.project_completed_work(scope, 0, &cleared).unwrap();
            let mut cards = page.items.iter().filter(|item| item.scope == list);
            let card = cards.next().unwrap();
            assert_eq!(card.task, update);
            assert_eq!(card.title, "Reorder list");
            assert_eq!(cards.next().unwrap().task, independent);
            assert!(cards.next().is_none());
            if scope != list {
                assert_eq!(page.summaries, [(list, "Reorder list".into())]);
            }
        }
        let dismissed = hull_core::ClearedResults {
            tasks: vec![update],
            through: None,
        };
        assert!(
            store
                .project_completed_work(list, 0, &dismissed)
                .unwrap()
                .items
                .iter()
                .all(|item| item.task == independent)
        );
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE tasks SET slice_id=NULL WHERE id=?1",
                    params![update.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        let page = store.project_completed_work(list, 0, &cleared).unwrap();
        assert!(!page.items.iter().any(|item| item.task == original));
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE tasks SET slice_id=?1 WHERE id=?2",
                    params![slice.to_string(), update.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        let through = store
            .project_completed_work(list, 0, &cleared)
            .unwrap()
            .items[0]
            .latest_delivery;
        let through = hull_core::ClearedResults {
            tasks: vec![],
            through: Some(through),
        };
        assert!(
            store
                .project_completed_work(list, 0, &through)
                .unwrap()
                .items
                .is_empty()
        );
        // A delegated final reply is displayed under the request that it revises.
        let (first_request, run) = start(lead, SeatId::HULL_LEAD, None, false);
        store
            .finish_run(run, hull_core::RunState::Completed, lead, None)
            .unwrap();
        let first_reply = deliver(lead, worker, Some(first_request), true, Some(User));
        next_revision.set(Some(first_request));
        let (second_request, run) = start(lead, SeatId::HULL_LEAD, None, false);
        store
            .finish_run(run, hull_core::RunState::Completed, lead, None)
            .unwrap();
        let second_reply = deliver(lead, worker, Some(second_request), true, Some(User));
        let page = store
            .project_completed_work(list, 0, &Default::default())
            .unwrap();
        assert!(page.items.iter().any(|item| item.task == second_reply));
        assert!(!page.items.iter().any(|item| item.task == first_reply));
        let dismissed = hull_core::ClearedResults {
            tasks: vec![second_reply],
            through: None,
        };
        let page = store.project_completed_work(list, 0, &dismissed).unwrap();
        assert!(!page.items.iter().any(|item| item.task == first_reply));
    }

    #[test]
    fn delivered_uses_durable_user_request_lineage() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        let project = ProjectId::new();
        let lead = SeatId::new();
        let worker = SeatId::new();
        store
            .create_project(project, "Project", root.path())
            .unwrap();
        store.create_seat(project, lead, "Lead", "lead").unwrap();
        store
            .create_seat(project, worker, "Worker", "worker")
            .unwrap();
        let make_work = |task, owner, requested| {
            let input = hull_core::CreateWorkInput {
                task,
                scope: Scope::of_project(project),
                title: "Work".into(),
                outcome: "Work".into(),
                done_condition: None,
                owner,
                input: vec![Message::from_text(Role::User, "Do work")],
            };
            if requested {
                store.create_user_requested_work(input).unwrap();
            } else {
                store.create_work(input).unwrap();
            }
        };
        let finish = |task, owner| {
            let run = RunId::new();
            store
                .begin_run(&hull_core::NewRun {
                    id: run,
                    target: hull_core::RunTarget::Project { project, task },
                    seat: owner,
                    route_id: "route".into(),
                    model: "model".into(),
                })
                .unwrap();
            store
                .finish_run_completing_work(
                    run,
                    owner,
                    AttemptId::FIRST,
                    task,
                    "done".into(),
                    &[],
                    None,
                )
                .unwrap();
        };
        let requested = TaskId::new();
        let lead_delegation = TaskId::new();
        let delegated = TaskId::new();
        let internal = TaskId::new();
        let accepted_legacy = TaskId::new();
        make_work(requested, lead, true);
        make_work(lead_delegation, lead, false);
        make_work(delegated, worker, false);
        make_work(internal, worker, false);
        make_work(accepted_legacy, lead, false);
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE tasks SET origin_task=?1 WHERE id=?2",
                    params![requested.to_string(), lead_delegation.to_string()],
                )?;
                connection.execute(
                    "UPDATE tasks SET origin_task=?1 WHERE id=?2",
                    params![lead_delegation.to_string(), delegated.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        finish(requested, lead);
        finish(lead_delegation, lead);
        finish(delegated, worker);
        finish(internal, worker);
        finish(accepted_legacy, lead);
        store.accept_task(accepted_legacy, Actor::User).unwrap();
        let page = store
            .project_completed_work(Scope::of_project(project), 0, &Default::default())
            .unwrap();
        assert!(page.items.iter().any(|item| item.task == requested));
        assert!(page.items.iter().any(|item| item.task == lead_delegation));
        assert!(page.items.iter().any(|item| item.task == delegated));
        assert!(page.items.iter().any(|item| item.task == accepted_legacy));
        assert!(!page.items.iter().any(|item| item.task == internal));
    }
}
