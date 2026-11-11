CREATE TABLE decision_snapshots(
    project_id TEXT NOT NULL REFERENCES projects(id),
    decision_id TEXT NOT NULL,
    cursor INTEGER NOT NULL REFERENCES events(cursor),
    urgency TEXT NOT NULL CHECK(urgency IN ('urgent','normal')),
    created_at TEXT NOT NULL,
    current_holder_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('open','answered','cancelled')),
    snapshot_json TEXT NOT NULL,
    PRIMARY KEY(decision_id,cursor)
);
CREATE TABLE events(
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    project_id TEXT REFERENCES projects(id),
    payload TEXT NOT NULL,
    aggregate_kind TEXT GENERATED ALWAYS AS (json_extract(payload,'$.aggregate.kind')) VIRTUAL,
    aggregate_id TEXT GENERATED ALWAYS AS (json_extract(payload,'$.aggregate.id')) VIRTUAL,
    CHECK(COALESCE(
        (project_id IS NULL AND json_type(payload,'$.scope')='object' AND json(json_extract(payload,'$.scope'))='{"kind":"owner_global"}')
        OR
        (project_id IS NULL AND json_type(payload,'$.scope')='object' AND json(json_extract(payload,'$.scope'))='{"kind":"host"}' AND json_extract(payload,'$.actor.kind')='seat' AND json_extract(payload,'$.actor.id')='00000000-0000-4000-8000-000000000001')
        OR
        (project_id IS NOT NULL AND json_type(payload,'$.scope')='object' AND json_extract(payload,'$.scope.kind')='project' AND json_type(payload,'$.scope.id')='object' AND json_type(payload,'$.scope.id.project')='text' AND json_extract(payload,'$.scope.id.project')=project_id),
        0
    ))
);
CREATE TABLE host_conversation_draft(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    revision INTEGER NOT NULL CHECK(revision>0),
    text TEXT NOT NULL
);
CREATE TABLE host_conversation_turns(
    command_id TEXT PRIMARY KEY,
    user_text TEXT NOT NULL,
    assistant_text TEXT,
    state TEXT NOT NULL CHECK(state IN ('pending','completed','failed','uncertain')),
    failure TEXT,
    created_at TEXT NOT NULL,
    CHECK((state='completed' AND assistant_text IS NOT NULL AND failure IS NULL) OR (state='failed' AND assistant_text IS NULL AND failure IS NOT NULL) OR (state IN ('pending','uncertain') AND assistant_text IS NULL AND failure IS NULL))
);
CREATE TABLE missions(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    goal TEXT,
    done_condition TEXT,
    UNIQUE(project_id,id)
);
-- GOAL 19: a message to a seat survives a crash until it is handed to the seat's turn.
CREATE TABLE pending_messages(
    id TEXT PRIMARY KEY,
    seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id),
    from_seat TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE pods(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE(project_id,name)
);
CREATE TABLE portable_definition_sources(
    project_id TEXT NOT NULL REFERENCES projects(id),
    entity_kind TEXT NOT NULL CHECK(entity_kind IN ('seat','mission','slice')),
    entity_id TEXT NOT NULL,
    path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    PRIMARY KEY(project_id,entity_kind,entity_id)
);
CREATE TABLE portable_project_definitions(
    project_id TEXT PRIMARY KEY REFERENCES projects(id),
    source_hash TEXT NOT NULL,
    manifest_version INTEGER NOT NULL CHECK(manifest_version=1),
    manifest_hash TEXT NOT NULL
);
CREATE TABLE project_mutation_rounds(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    seat_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    tool_round INTEGER NOT NULL CHECK(tool_round > 0),
    root_identity TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('available','unavailable')) DEFAULT 'available',
    UNIQUE(project_id,run_id,tool_round),
    FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id)
);
CREATE TABLE project_mutation_snapshots(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    round_id INTEGER NOT NULL REFERENCES project_mutation_rounds(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    before_exists INTEGER NOT NULL CHECK(before_exists IN (0,1)),
    before_bytes BLOB,
    before_hash TEXT,
    after_hash TEXT,
    state TEXT NOT NULL CHECK(state IN ('pending','installed')) DEFAULT 'pending',
    UNIQUE(round_id,path),
    CHECK((before_exists=1 AND before_bytes IS NOT NULL AND before_hash IS NOT NULL) OR (before_exists=0 AND before_bytes IS NULL AND before_hash IS NULL))
);
CREATE TABLE projects(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    root TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0 CHECK(sort_order >= 0),
    archived_at TEXT,
    lead_state TEXT NOT NULL DEFAULT 'uninitialized' CHECK(lead_state IN ('uninitialized','designated','revoked')),
    lead_seat_id TEXT REFERENCES seats(id),
    CHECK((lead_state='designated' AND lead_seat_id IS NOT NULL) OR (lead_state IN ('uninitialized','revoked') AND lead_seat_id IS NULL))
);
CREATE TABLE queue_items(
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id),
    owner TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','completed','cancelled')),
    version INTEGER NOT NULL DEFAULT 1,
    blocked_reason TEXT,
    blocked_event_cursor INTEGER REFERENCES events(cursor)
);
CREATE TABLE away_interval_blockers(
    interval_id TEXT NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    event_cursor INTEGER NOT NULL REFERENCES events(cursor),
    PRIMARY KEY(interval_id,event_cursor)
);
CREATE TABLE settings(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    away INTEGER NOT NULL CHECK(away IN (0,1)),
    current_interval TEXT,
    revision INTEGER NOT NULL CHECK(revision>0),
    CHECK((away=0 AND current_interval IS NULL) OR (away=1 AND current_interval IS NOT NULL))
);
INSERT INTO settings(singleton,away,current_interval,revision) VALUES(1,0,NULL,1);
CREATE TABLE away_intervals(
    id TEXT PRIMARY KEY,
    started_at TEXT NOT NULL,
    start_cursor INTEGER NOT NULL REFERENCES events(cursor),
    start_revision INTEGER NOT NULL,
    ended_at TEXT,
    end_cursor INTEGER REFERENCES events(cursor),
    end_revision INTEGER,
    CHECK((ended_at IS NULL AND end_cursor IS NULL AND end_revision IS NULL) OR
          (ended_at IS NOT NULL AND end_cursor IS NOT NULL AND end_revision IS NOT NULL))
);
CREATE TABLE routine_occurrences(
    project_id TEXT NOT NULL REFERENCES projects(id),
    occurrence_id TEXT NOT NULL UNIQUE,
    routine_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    occurrence_key_json TEXT NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('pending','held','skipped','coalesced','enqueued','delivered','running','interrupted','completed','cancelled','failed')),
    command_id TEXT NOT NULL UNIQUE,
    occurrence_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY(project_id,occurrence_id),
    UNIQUE(project_id,occurrence_key_json),
    FOREIGN KEY(project_id,routine_id) REFERENCES routines(project_id,routine_id)
);
CREATE TABLE routines(
    project_id TEXT NOT NULL REFERENCES projects(id),
    routine_id TEXT NOT NULL UNIQUE,
    revision INTEGER NOT NULL CHECK(revision > 0),
    definition_json TEXT NOT NULL,
    deleted_at TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(project_id,routine_id)
);
CREATE TABLE runs(
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id),
    task_id TEXT REFERENCES tasks(id),
    seat_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('running','completed','failed','cancelled','interrupted')),
    attempt INTEGER NOT NULL DEFAULT 1 CHECK(attempt > 0),
    route_id TEXT NOT NULL,
    model TEXT NOT NULL,
    routine_id TEXT,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    error TEXT,
    source_queue_item_id TEXT REFERENCES queue_items(id),
    UNIQUE(project_id,id),
    CHECK((project_id IS NULL)=(task_id IS NULL))
);
CREATE UNIQUE INDEX one_running_run_per_seat ON runs(seat_id) WHERE state='running';
CREATE TABLE seat_todo_plans(
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL REFERENCES seats(id),
    revision INTEGER NOT NULL CHECK(revision > 0),
    items_json TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    event_cursor INTEGER NOT NULL REFERENCES events(cursor),
    PRIMARY KEY(project_id,seat_id)
);
CREATE TABLE seat_turn_limits(
    seat_id TEXT PRIMARY KEY REFERENCES seats(id) ON DELETE CASCADE,
    max_rounds INTEGER CHECK(max_rounds IS NULL OR max_rounds > 0)
);
CREATE TABLE seats(
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id),
    name TEXT NOT NULL,
    role TEXT NOT NULL,
    created_at TEXT NOT NULL,
    pod_id TEXT REFERENCES pods(id),
    model_route_current_json TEXT,
    model_route_pending_json TEXT,
    model_route_revision INTEGER NOT NULL DEFAULT 0 CHECK(model_route_revision >= 0),
    model_route_outcome TEXT CHECK(model_route_outcome IS NULL OR model_route_outcome IN ('applied','pending','superseded','cleared','failed')),
    working_directory_revision INTEGER NOT NULL DEFAULT 0 CHECK(working_directory_revision >= 0),
    working_directory_path TEXT,
    context_start_id INTEGER NOT NULL DEFAULT 0,
    CHECK((id='00000000-0000-4000-8000-000000000001' AND project_id IS NULL) OR (id!='00000000-0000-4000-8000-000000000001' AND project_id IS NOT NULL))
);
CREATE TABLE slices(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    mission_id TEXT NOT NULL,
    name TEXT NOT NULL,
    UNIQUE(project_id,mission_id,id),
    FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id)
);
CREATE TABLE tasks(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL
);
CREATE TABLE transcripts(
    id INTEGER PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    sequence INTEGER NOT NULL CHECK(sequence >= 0),
    attempt INTEGER NOT NULL CHECK(attempt > 0),
    created_at TEXT NOT NULL,
    message_json TEXT NOT NULL,
    UNIQUE(run_id,sequence)
);
-- GOAL 3, 14: one row per provider response, summed per seat and per mission.
CREATE TABLE usage(
    id INTEGER PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    attempt INTEGER NOT NULL CHECK(attempt > 0),
    seat_id TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id),
    mission_id TEXT,
    model TEXT NOT NULL,
    input_tokens INTEGER NOT NULL CHECK(input_tokens >= 0),
    output_tokens INTEGER NOT NULL CHECK(output_tokens >= 0),
    cache_read_tokens INTEGER NOT NULL CHECK(cache_read_tokens >= 0),
    cache_write_tokens INTEGER NOT NULL CHECK(cache_write_tokens >= 0),
    cost_microusd INTEGER CHECK(cost_microusd IS NULL OR cost_microusd >= 0),
    at TEXT NOT NULL
);
CREATE INDEX usage_by_project ON usage(project_id);
CREATE TABLE user_behavior_cursors(
    project_id TEXT NOT NULL REFERENCES projects(id),
    model_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    checkpoint_cursor INTEGER NOT NULL CHECK(checkpoint_cursor>=0),
    enable_cursor INTEGER NOT NULL CHECK(enable_cursor>=0),
    checkpoint_revision INTEGER NOT NULL CHECK(checkpoint_revision>=0),
    control_revision INTEGER NOT NULL CHECK(control_revision>0),
    PRIMARY KEY(project_id,model_id,source_id),
    FOREIGN KEY(model_id,source_id) REFERENCES user_model_sources(model_id,source_id),
    CHECK(checkpoint_cursor>=enable_cursor)
);
CREATE TABLE user_model_aggregates(
    model_id TEXT PRIMARY KEY,
    scope_json TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id),
    state_revision INTEGER NOT NULL CHECK(state_revision>=0),
    evidence_cursor INTEGER NOT NULL CHECK(evidence_cursor>=0),
    source_set_revision INTEGER NOT NULL CHECK(source_set_revision>=0),
    controls_json TEXT NOT NULL,
    active_revision_id TEXT,
    last_actor_json TEXT,
    CHECK((project_id IS NULL AND json(scope_json)='"OwnerGlobal"') OR (project_id IS NOT NULL AND json_type(scope_json,'$.Project')='text' AND json_extract(scope_json,'$.Project')=project_id))
);
CREATE TABLE user_model_episodes(
    model_id TEXT NOT NULL REFERENCES user_model_aggregates(model_id),
    evidence_cursor INTEGER NOT NULL CHECK(evidence_cursor>0),
    episode_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    dedup_key TEXT NOT NULL,
    episode_json TEXT NOT NULL,
    PRIMARY KEY(model_id,evidence_cursor),
    UNIQUE(model_id,episode_id),
    UNIQUE(model_id,source_id,dedup_key),
    FOREIGN KEY(model_id,source_id) REFERENCES user_model_sources(model_id,source_id)
);
CREATE TABLE user_model_revisions(
    model_id TEXT NOT NULL REFERENCES user_model_aggregates(model_id),
    revision_id TEXT NOT NULL UNIQUE,
    revision_number INTEGER NOT NULL CHECK(revision_number>0),
    previous_revision_id TEXT,
    revision_json TEXT NOT NULL,
    PRIMARY KEY(model_id,revision_id),
    UNIQUE(model_id,revision_number)
);
CREATE TABLE user_model_sources(
    model_id TEXT NOT NULL REFERENCES user_model_aggregates(model_id),
    source_id TEXT NOT NULL,
    registered_revision INTEGER NOT NULL CHECK(registered_revision>0),
    source_json TEXT NOT NULL,
    PRIMARY KEY(model_id,source_id)
);
CREATE TABLE wake_intents(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    task_id TEXT NOT NULL REFERENCES tasks(id),
    target_seat TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','delivered')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_failure TEXT CHECK(last_failure IS NULL OR last_failure IN ('transient','target_unavailable','stale_owner','cancelled')),
    revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0),
    stop_reason TEXT CHECK(stop_reason IS NULL OR stop_reason IN ('attempts_exhausted')),
    continuation_context TEXT
);
CREATE TABLE work_acceptances(
    task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
    revision INTEGER NOT NULL CHECK(revision > 0),
    actor_json TEXT NOT NULL,
    accepted_at TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    outcome_revision INTEGER CHECK(outcome_revision IS NULL OR outcome_revision > 0)
);
CREATE TABLE work_cancellations(
    task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
    source_item_id TEXT NOT NULL REFERENCES queue_items(id),
    source_run_id TEXT NOT NULL REFERENCES runs(id),
    source_attempt INTEGER NOT NULL CHECK(source_attempt > 0),
    revision INTEGER NOT NULL CHECK(revision > 0),
    reason TEXT NOT NULL,
    actor_json TEXT NOT NULL,
    declared_at TEXT NOT NULL,
    evidence_json TEXT NOT NULL
);
CREATE TABLE work_evidence(
    task_id TEXT NOT NULL REFERENCES work_intents(task_id),
    item_id TEXT NOT NULL REFERENCES queue_items(id),
    artifact_json TEXT NOT NULL,
    actor_json TEXT NOT NULL,
    attached_at TEXT NOT NULL,
    event_cursor INTEGER REFERENCES events(cursor),
    PRIMARY KEY(task_id,item_id,artifact_json)
);
CREATE TABLE work_execution_inputs(
    task_id TEXT PRIMARY KEY REFERENCES tasks(id),
    project_id TEXT NOT NULL REFERENCES projects(id),
    revision INTEGER NOT NULL CHECK(revision > 0),
    artifact_json TEXT NOT NULL
);
CREATE TABLE work_intents(
    task_id TEXT PRIMARY KEY REFERENCES tasks(id),
    project_id TEXT NOT NULL REFERENCES projects(id),
    mission_id TEXT,
    slice_id TEXT,
    outcome TEXT NOT NULL,
    done_condition TEXT NOT NULL,
    source_revision_json TEXT,
    revision INTEGER NOT NULL CHECK(revision > 0),
    FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id),
    FOREIGN KEY(project_id,mission_id,slice_id) REFERENCES slices(project_id,mission_id,id)
);
CREATE TABLE work_outcomes(
    task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
    source_item_id TEXT NOT NULL REFERENCES queue_items(id),
    revision INTEGER NOT NULL CHECK(revision > 0),
    result TEXT NOT NULL,
    actor_json TEXT NOT NULL,
    declared_at TEXT NOT NULL,
    evidence_json TEXT NOT NULL
);
CREATE INDEX decision_snapshots_by_inbox ON decision_snapshots(project_id,state,urgency,created_at,decision_id,cursor);
CREATE INDEX decision_snapshots_by_project_cursor ON decision_snapshots(project_id,cursor,decision_id);
CREATE INDEX events_by_project_cursor ON events(project_id,cursor);
CREATE INDEX events_by_aggregate ON events(aggregate_kind,aggregate_id,cursor);
CREATE UNIQUE INDEX one_pending_queue_item_per_task ON queue_items(task_id) WHERE state='pending';
CREATE INDEX pods_by_project_created ON pods(project_id,created_at,id);
CREATE INDEX project_mutation_rounds_by_seat ON project_mutation_rounds(seat_id,id);
CREATE INDEX project_mutation_snapshots_by_round ON project_mutation_snapshots(round_id,id);
CREATE INDEX projects_by_archive_order ON projects(archived_at,sort_order,id);
CREATE INDEX routine_occurrences_by_routine_created ON routine_occurrences(project_id,routine_id,created_at,occurrence_id);
CREATE INDEX routine_occurrences_by_run ON routine_occurrences(project_id,json_extract(occurrence_json,'$.run'));
CREATE INDEX routine_occurrences_by_task ON routine_occurrences(project_id,json_extract(occurrence_json,'$.task'));
CREATE INDEX routine_occurrences_by_wake ON routine_occurrences(project_id,json_extract(occurrence_json,'$.wake'));
CREATE INDEX routines_by_project_updated ON routines(project_id,deleted_at,updated_at,routine_id);
CREATE INDEX runs_by_project_state ON runs(project_id,state);
CREATE INDEX seats_by_project_created ON seats(project_id,created_at,id);
CREATE INDEX seats_by_project_pod ON seats(project_id,pod_id,created_at,id);
CREATE INDEX user_model_sources_by_registration ON user_model_sources(model_id,registered_revision,source_id);
