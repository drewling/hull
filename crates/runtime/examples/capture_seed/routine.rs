use hull_core::{
    AttemptId, CreateRoutineInput, Message, MissedRunPolicy, PinnedRoutineWork, ProjectId,
    Recurrence, Role, RoutineDefinition, RoutineId, RoutineRevision, RunId, Scope, SeatId,
    Timestamp, ValidatedZone,
};
use hull_runtime::Runtime;
use std::{fs, path::Path};

pub(super) async fn seed_result(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
) -> Result<(), Box<dyn std::error::Error>> {
    let target = SeatId::new();
    runtime
        .create_seat(project, target, "Builder".into(), "worker".into())
        .await?;
    let mut definition = definition(project, target, "Daily release review".into())?;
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
        .and_then(|run| run.task)
        .ok_or("routine was not admitted")?;
    let run = RunId::new();
    let text = "The release checklist is reviewed and the summary is ready.";
    let message = Message::from_text(Role::Assistant, text);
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
    store.finish_run_completing_work(
        run,
        target,
        AttemptId::FIRST,
        task,
        "Checklist reviewed.".into(),
        &[evidence],
        None,
    )?;
    Ok(())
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

fn definition(
    project: ProjectId,
    target: SeatId,
    outcome: String,
) -> Result<RoutineDefinition, hull_core::RoutineError> {
    Ok(RoutineDefinition {
        runs_started: 0,
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::of_project(project),
        target,
        work: PinnedRoutineWork {
            outcome,
            done_condition: Some("The checklist is reviewed".into()),
            instruction: "Review the release checklist.".into(),
        },
        recurrence: Recurrence::Daily {
            repeat: Default::default(),
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: ValidatedZone::parse("Etc/UTC")?,
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
        report_requested: false,
    })
}
