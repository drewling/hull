use super::{request, seat_held, setup};
use hull_core::{
    Actor, DecisionId, DecisionInboxFilter, DecisionInboxPage, DecisionUrgency, ProjectId,
};
use hull_store::{CreateDecisionInput, Store};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn read_page(store: &Store, project: ProjectId, after: Option<DecisionId>) -> DecisionInboxPage {
    store
        .decision_inbox_page(
            Actor::User,
            &[project],
            false,
            DecisionInboxFilter::InProgressElsewhere,
            after,
            20,
        )
        .unwrap()
}

fn measure_serial(store: &Store, project: ProjectId) -> Vec<Duration> {
    (0..16)
        .map(|_| {
            let started = Instant::now();
            let page = read_page(store, project, None);
            let elapsed = started.elapsed();
            assert_eq!(page.decisions.len(), 20);
            assert!(page.next_after_id.is_some());
            elapsed
        })
        .collect()
}

fn measure_concurrent(store: &Store, project: ProjectId) -> Vec<Duration> {
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let readers = (0..4)
        .map(|_| {
            let barrier = barrier.clone();
            let store = store.clone();
            std::thread::spawn(move || {
                barrier.wait();
                (0..8)
                    .map(|_| {
                        let started = Instant::now();
                        let page = read_page(&store, project, None);
                        let elapsed = started.elapsed();
                        assert_eq!(page.decisions.len(), 20);
                        assert!(page.next_after_id.is_some());
                        elapsed
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    readers
        .into_iter()
        .flat_map(|reader| reader.join().unwrap())
        .collect()
}

fn percentile(samples: &[Duration], percentile: usize) -> Duration {
    let position = (samples.len() - 1) * percentile;
    let lower_index = position / 100;
    let remainder = position % 100;
    let lower = samples[lower_index].as_nanos();
    let upper = samples[(lower_index + 1).min(samples.len() - 1)].as_nanos();
    let interpolated = lower + (upper - lower) * remainder as u128 / 100;
    Duration::from_nanos(u64::try_from(interpolated).unwrap())
}

fn assert_index_order(plan: &[String]) {
    assert!(
        plan.iter()
            .any(|line| line.contains("SEARCH") && line.contains("decisions_by_inbox")),
        "single-project inbox query must seek through decisions_by_inbox: {plan:?}"
    );
    assert!(
        plan.iter()
            .any(|line| line.contains("(created_at,decision_id)>(?,?)")),
        "single-project inbox query must seek to the cursor: {plan:?}"
    );
    assert!(
        !plan.iter().any(|line| line.contains("USE TEMP B-TREE")),
        "single-project inbox query must preserve index order: {plan:?}"
    );
}

fn seed_open_decisions(
    directory: &TempDir,
    project: ProjectId,
    template_id: DecisionId,
) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    connection
        .execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<49999)
             INSERT INTO decisions(
                 project_id,decision_id,requester_seat_id,source_run_id,source_attempt,
                 source_message_id,source_call_id,urgency,created_at,current_holder_json,state,
                 revision,mission_id,slice_id,origin_task_id,route_json,current_hop,blocked_json,
                 question_kind,question,response_options_json,evidence_json,proposal_json,
                 review_links_json,blocker_task_id,blocker_owner_id,away_triage_json,
                 ambiguous_triage_json,answer_command_json
             )
             SELECT template.project_id,
                    printf('a0000000-0000-4000-8000-%012x',n.x),
                    template.requester_seat_id,NULL,NULL,NULL,NULL,'normal',template.created_at,
                    template.current_holder_json,'open',template.revision,template.mission_id,
                    template.slice_id,template.origin_task_id,template.route_json,template.current_hop,
                    template.blocked_json,template.question_kind,template.question,
                    template.response_options_json,template.evidence_json,template.proposal_json,
                    template.review_links_json,template.blocker_task_id,template.blocker_owner_id,
                    template.away_triage_json,template.ambiguous_triage_json,NULL
             FROM decisions AS template CROSS JOIN n
             WHERE template.decision_id=?1",
            rusqlite::params![template_id.to_string()],
        )
        .unwrap();
    let open_decisions: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM decisions WHERE project_id=?1 AND state='open'",
            rusqlite::params![project.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(open_decisions, 50_000);
    connection
}

fn assert_first_page_query_plans(
    connection: &rusqlite::Connection,
    project: ProjectId,
    actor_json: &str,
) {
    let query = format!(
        "EXPLAIN QUERY PLAN {}",
        include_str!("../../../src/decision/single_project_inbox_page.sql")
    );
    for urgency in ["urgent", "normal"] {
        let plan: Vec<String> = connection
            .prepare(&query)
            .unwrap()
            .query_map(
                rusqlite::params![
                    project.to_string(),
                    "open",
                    urgency,
                    None::<String>,
                    None::<String>,
                    actor_json,
                    0_i64,
                    21_i64,
                ],
                |row| row.get(3),
            )
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_index_order(&plan);
    }
}

fn assert_after_query_plan(
    connection: &rusqlite::Connection,
    project: ProjectId,
    actor_json: &str,
) -> DecisionId {
    let cursor: (String, String) = connection
        .query_row(
            "SELECT created_at,decision_id FROM decisions WHERE project_id=?1 AND state='open' AND urgency='normal'
             ORDER BY created_at,decision_id LIMIT 1 OFFSET 49000",
            rusqlite::params![project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let query = format!(
        "EXPLAIN QUERY PLAN {}",
        include_str!("../../../src/decision/single_project_inbox_page.sql")
    );
    let plan: Vec<String> = connection
        .prepare(&query)
        .unwrap()
        .query_map(
            rusqlite::params![
                project.to_string(),
                "open",
                "normal",
                cursor.0.as_str(),
                cursor.1.as_str(),
                actor_json,
                0_i64,
                21_i64,
            ],
            |row| row.get(3),
        )
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_index_order(&plan);
    serde_json::from_value(cursor.1.into()).unwrap()
}

fn assert_single_project_query_plans(
    connection: &rusqlite::Connection,
    project: ProjectId,
) -> DecisionId {
    let actor_json = serde_json::to_string(&Actor::User).unwrap();
    assert_first_page_query_plans(connection, project, &actor_json);
    assert_after_query_plan(connection, project, &actor_json)
}

fn assert_page_ordering(store: &Store, project: ProjectId) {
    let first = read_page(store, project, None);
    assert_eq!(first.decisions.len(), 20);
    assert!(first.next_after_id.is_some());
    assert!(
        first
            .decisions
            .iter()
            .all(|decision| decision.request.urgency == DecisionUrgency::Normal)
    );
    assert!(
        first
            .decisions
            .windows(2)
            .all(|pair| pair[0].request.id < pair[1].request.id)
    );
    let cursor = first.next_after_id.unwrap();
    let last_id = first.decisions.last().unwrap().request.id;
    let second = read_page(store, project, Some(cursor));
    assert_eq!(second.decisions.len(), 20);
    assert!(second.next_after_id.is_some());
    assert!(second.decisions.first().unwrap().request.id > last_id);
}

fn report_page_timings(store: &Store, project: ProjectId) {
    let mut serial = measure_serial(store, project);
    serial.sort_unstable();
    let mut concurrent = measure_concurrent(store, project);
    concurrent.sort_unstable();
    eprintln!(
        "50,000 open decisions, page 20: serial n={} p50={:?} p95={:?} max={:?}; four readers x eight calls n={} p50={:?} p95={:?} max={:?}",
        serial.len(),
        percentile(&serial, 50),
        percentile(&serial, 95),
        serial[serial.len() - 1],
        concurrent.len(),
        percentile(&concurrent, 50),
        percentile(&concurrent, 95),
        concurrent[concurrent.len() - 1],
    );
}

#[test]
fn single_project_inbox_page_uses_index_for_fifty_thousand_open_decisions() {
    let (directory, store, project, requester, task, item, owner) = setup();
    let question = seat_held(request(project, requester, task, item), requester);
    let template_id = question.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    let connection = seed_open_decisions(&directory, project, template_id);
    let deep_cursor = assert_single_project_query_plans(&connection, project);
    drop(connection);
    assert_page_ordering(&store, project);
    let deep_page = read_page(&store, project, Some(deep_cursor));
    assert_eq!(deep_page.decisions.len(), 20);
    assert!(
        deep_page
            .decisions
            .iter()
            .all(|item| item.request.id > deep_cursor)
    );
    report_page_timings(&store, project);
}
