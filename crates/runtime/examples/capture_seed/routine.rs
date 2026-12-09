use hull_core::{
    AttemptId, ContentBlock, CreateRoutineInput, Message, MessageId, MissedRunPolicy,
    PinnedRoutineWork, ProjectId, Recurrence, Role, RoutineDefinition, RoutineId, RoutineRevision,
    RunId, RunState, Scope, SeatId, Timestamp, ValidatedZone,
};
use hull_runtime::Runtime;
use std::{fs, path::Path};

pub(super) async fn seed_instruction(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
    complex: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = SeatId::new();
    runtime
        .create_seat(project, target, "Builder".into(), "implementer".into())
        .await?;
    let payload = if complex {
        let messages = ["Review the release checklist.", "Summarize the result."]
            .into_iter()
            .map(|text| {
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                )
            })
            .collect();
        runtime
            .write_task_execution_input_artifact(project, hull_core::TaskId::new(), messages)
            .await?
    } else {
        runtime
            .author_routine_input(project, "Review the release checklist.".into())
            .await?
    };
    let path = root.join("artifacts").join(payload.path.as_str());
    let definition = definition(project, target, payload, "Daily release review".into())?;
    let routine = definition.id;
    runtime
        .create_routine(CreateRoutineInput {
            scheduled_at: Timestamp::now(),
            definition,
        })
        .await?;
    runtime
        .set_routine_paused(hull_core::SetRoutinePausedInput {
            routine,
            paused_at: Timestamp::now(),
            paused: true,
        })
        .await?;
    if !complex {
        fs::write(path, b"corrupt scratch instruction")?;
    }
    set_destination(root, project)
}

pub(super) async fn seed_result(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = SeatId::new();
    runtime
        .create_seat(project, target, "Builder".into(), "worker".into())
        .await?;
    let payload = runtime
        .author_routine_input(project, "Review the release checklist.".into())
        .await?;
    let mut definition = definition(project, target, payload, "Daily release review".into())?;
    let routine = definition.id;
    let now = Timestamp::now();
    definition.recurrence = Recurrence::OneOff { at: now };
    let input = CreateRoutineInput {
        scheduled_at: now,
        definition,
    };
    runtime.create_routine(input).await?;
    let candidate = runtime
        .prepare_scheduled_occurrence(project, routine, now)
        .await?
        .ok_or("routine was not due")?;
    let task = runtime
        .admit_scheduled_occurrence(project, candidate)
        .await?
        .task
        .ok_or("routine was not admitted")?;
    let run = RunId::new();
    let text = "The release checklist is reviewed and the summary is ready.".into();
    let message = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::Text { text }],
    );
    let evidence = runtime
        .write_work_evidence_artifact(project, run, &message)
        .await?;
    runtime.shutdown(hull_runtime::ShutdownMode::Drain).await?;
    let store = hull_store::Store::open(root.join("hull.sqlite"))?;
    store.begin_run(&hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project { project, task },
        seat: target,
        route_id: "capture".into(),
        model: "capture".into(),
    })?;
    store.declare_work_completed(
        task,
        run,
        AttemptId::FIRST,
        target,
        "Checklist reviewed.".into(),
        vec![evidence],
    )?;
    store.finish_run(run, RunState::Completed, target, None)?;
    Ok(())
}

pub(super) async fn seed_page_failure(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = SeatId::new();
    runtime
        .create_seat(project, target, "Builder".into(), "implementer".into())
        .await?;
    let payload = runtime
        .author_routine_input(project, "Review the release checklist.".into())
        .await?;
    // The app displays 50 routines per page; one more is needed to reach continuation.
    for index in 0..51 {
        let definition = definition(
            project,
            target,
            payload.clone(),
            format!("Routine {index:02}"),
        )?;
        runtime
            .create_routine(CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition,
            })
            .await?;
    }
    set_destination(root, project)
}

pub(super) async fn seed_restart(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let seat = SeatId::new();
    runtime.create_seat(project, seat, "Builder".into(), "worker".into()).await?;
    let now = Timestamp::now().as_utc();
    let earlier = Timestamp::from_utc(now.checked_sub(std::time::Duration::from_secs(4 * 86_400))?)
        .ok_or("invalid simulated setup time")?;
    let upcoming = Timestamp::from_utc(now.checked_add(std::time::Duration::from_secs(20))?)
        .ok_or("invalid upcoming time")?;
    let expired = Timestamp::from_utc(now.checked_sub(std::time::Duration::from_secs(25 * 3600))?)
        .ok_or("invalid expired time")?;
    let zone = ValidatedZone::parse("America/Chicago")?;
    let local = now
        .checked_sub(std::time::Duration::from_secs(30 * 60))?
        .to_zoned(jiff::tz::TimeZone::get(zone.name())?)
        .time()
        .with()
        .nanosecond(0)
        .build()?;
    let daily = Recurrence::Daily { at_local: local, zone };
    let mut routines = serde_json::Map::new();
    for (name, prompt, recurrence, enabled) in [
        ("catch_up", "HULL_WINDOWS_COMPLETE", daily.clone(), true),
        ("upcoming", "HULL_WINDOWS_CANCEL", Recurrence::OneOff { at: upcoming }, true),
        ("expired", "HULL_WINDOWS_RECOVER", Recurrence::OneOff { at: expired }, true),
        ("paused", "HULL_WINDOWS_RECOVER", daily, false),
    ] {
        let payload = runtime.author_routine_input(project, prompt.into()).await?;
        let mut routine = definition(project, seat, payload, format!("Routine {name}"))?;
        let id = routine.id;
        routine.recurrence = recurrence;
        routine.enabled = enabled;
        runtime.create_routine(CreateRoutineInput { scheduled_at: earlier, definition: routine }).await?;
        routines.insert(name.to_owned(), serde_json::json!(id.to_string()));
    }
    fs::write(root.join("routine-restart-fixture.json"), serde_json::to_vec(&serde_json::json!({
        "routines": routines, "upcoming_at": upcoming.to_string(),
    }))?)?;
    set_destination(root, project)
}

pub(super) fn set_destination(
    root: &Path,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    fs::write(
        root.join("last-destination.json"),
        serde_json::to_vec(&serde_json::json!({
            "destination": "Routines", "project": project, "seat": null
        }))?,
    )?;
    Ok(())
}

pub(super) fn corrupt_second_page(
    root: &Path,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let connection = rusqlite::Connection::open(root.join("hull.sqlite"))?;
    let (id, definition): (String, String) = connection.query_row(
        "SELECT routine_id, definition_json FROM routines WHERE project_id=?1 ORDER BY deleted_at IS NOT NULL, updated_at DESC, routine_id LIMIT 1 OFFSET 50",
        [project.to_string()], |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    fs::write(
        root.join("routine-page-original.json"),
        serde_json::to_vec(&serde_json::json!({"id": id, "definition": definition}))?,
    )?;
    connection.execute(
        "UPDATE routines SET definition_json='{' WHERE routine_id=?1",
        [id],
    )?;
    Ok(())
}

fn definition(
    project: ProjectId,
    target: SeatId,
    payload: hull_core::ArtifactRef,
    outcome: String,
) -> Result<RoutineDefinition, hull_core::RoutineError> {
    Ok(RoutineDefinition {
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::of_project(project),
        target,
        work: PinnedRoutineWork {
            outcome,
            done_condition: "The checklist is reviewed".into(),
            payload,
        },
        recurrence: Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("Etc/UTC")?,
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    })
}
