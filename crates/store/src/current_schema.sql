CREATE TABLE attempts(
    run_id TEXT NOT NULL REFERENCES runs(id),
    attempt_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('running','completed','failed','cancelled','interrupted')),
    route_json TEXT NOT NULL,
    owner_seat TEXT NOT NULL,
    owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
    provider_dispatch_certainty TEXT CHECK(provider_dispatch_certainty IS NULL OR provider_dispatch_certainty IN ('not_dispatched','may_have_dispatched')),
    PRIMARY KEY(run_id,attempt_id)
);
CREATE TABLE blocked_run_resumes(
    run_id TEXT PRIMARY KEY REFERENCES runs(id),
    attempt_id TEXT NOT NULL,
    transcript_high_water INTEGER CHECK(transcript_high_water IS NULL OR transcript_high_water >= 0),
    transcript_fingerprint TEXT NOT NULL,
    block_command_id TEXT NOT NULL UNIQUE REFERENCES receipts(command_id),
    FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
);
CREATE TABLE context_compaction_checkpoint_invalidations(
    project_id TEXT NOT NULL,
    seat_id TEXT NOT NULL,
    checkpoint_revision INTEGER NOT NULL CHECK(checkpoint_revision > 0),
    checkpoint_hash TEXT NOT NULL,
    root_revision INTEGER NOT NULL CHECK(root_revision > 0),
    root_hash TEXT NOT NULL,
    reason TEXT NOT NULL CHECK(reason IN ('artifact_missing','unsafe_artifact','content_mismatch')),
    command_id TEXT NOT NULL REFERENCES receipts(command_id),
    event_cursor INTEGER NOT NULL REFERENCES events(cursor),
    PRIMARY KEY(project_id,seat_id,checkpoint_revision),
    FOREIGN KEY(project_id,seat_id,checkpoint_revision) REFERENCES context_compaction_checkpoints(project_id,seat_id,revision)
);
CREATE TABLE context_compaction_checkpoints(
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    seat_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    checkpoint_hash TEXT NOT NULL,
    parent_hash TEXT,
    authority_run TEXT,
    authority_attempt TEXT,
    manual_command_id TEXT UNIQUE REFERENCES receipts(command_id),
    source_run TEXT NOT NULL,
    source_attempt TEXT NOT NULL,
    source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
    source_transcript_fingerprint TEXT NOT NULL,
    covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
    covered_through TEXT,
    source_prefix_hash TEXT NOT NULL,
    owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
    format_version INTEGER NOT NULL CHECK(format_version > 0),
    summary_version INTEGER NOT NULL CHECK(summary_version > 0),
    PRIMARY KEY(project_id,seat_id,revision),
    UNIQUE(project_id,seat_id,checkpoint_hash),
    CHECK((manual_command_id IS NULL AND authority_run IS NOT NULL AND authority_attempt IS NOT NULL) OR (manual_command_id IS NOT NULL AND authority_run IS NULL AND authority_attempt IS NULL)),
    FOREIGN KEY(authority_run,authority_attempt) REFERENCES attempts(run_id,attempt_id),
    FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
    FOREIGN KEY(project_id,seat_id,parent_hash) REFERENCES context_compaction_checkpoints(project_id,seat_id,checkpoint_hash)
);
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
CREATE TABLE effects(
    effect_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    attempt_id TEXT NOT NULL,
    call_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    arguments_hash TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('intent','dispatched','settled','unknown')),
    outcome_json TEXT,
    dispatch_seat TEXT,
    dispatch_generation INTEGER,
    FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
);
CREATE TABLE events(
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    project_id TEXT REFERENCES projects(id),
    payload TEXT NOT NULL,
    CHECK(COALESCE(
        (project_id IS NULL AND json_type(payload,'$.scope')='object' AND json(json_extract(payload,'$.scope'))='{"kind":"owner_global"}')
        OR
        (project_id IS NOT NULL AND json_type(payload,'$.scope')='object' AND json_type(payload,'$.scope.kind') IS NULL AND json_type(payload,'$.scope.project')='text' AND json_extract(payload,'$.scope.project')=project_id),
        0
    ))
);
CREATE TABLE generate_admissions(
    command_id TEXT PRIMARY KEY REFERENCES receipts(command_id),
    run_id TEXT NOT NULL REFERENCES runs(id),
    attempt_id TEXT NOT NULL
);
CREATE TABLE held_deliveries(
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL REFERENCES seats(id),
    original_generation INTEGER CHECK(original_generation IS NULL OR original_generation > 0),
    source_command_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
    revision INTEGER NOT NULL CHECK(revision > 0),
    disposition TEXT NOT NULL CHECK(disposition IN ('held','retired','submitted')),
    retired_reason TEXT CHECK(retired_reason IS NULL OR retired_reason IN ('user_discarded','superseded')),
    retired_actor TEXT,
    disposition_command_id TEXT,
    disposition_at TEXT,
    record_json TEXT NOT NULL,
    CHECK((disposition='held' AND disposition_command_id IS NULL AND disposition_at IS NULL) OR (disposition!='held' AND disposition_command_id IS NOT NULL AND disposition_at IS NOT NULL))
);
CREATE TABLE host_conversation_draft(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    revision INTEGER NOT NULL CHECK(revision>0),
    text TEXT NOT NULL
);
CREATE TABLE host_conversation_turns(
    command_id TEXT PRIMARY KEY,
    payload_hash TEXT NOT NULL,
    user_text TEXT NOT NULL,
    assistant_text TEXT,
    state TEXT NOT NULL CHECK(state IN ('pending','completed','failed','uncertain')),
    failure TEXT,
    created_at TEXT NOT NULL,
    CHECK((state='completed' AND assistant_text IS NOT NULL AND failure IS NULL) OR (state='failed' AND assistant_text IS NULL AND failure IS NOT NULL) OR (state IN ('pending','uncertain') AND assistant_text IS NULL AND failure IS NULL))
);
CREATE TABLE human_control_leases(
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK(generation > 0),
    control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
    expires_at TEXT NOT NULL,
    PRIMARY KEY(project_id,seat_id)
);
CREATE TABLE human_control_state(
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL,
    generation INTEGER CHECK(generation IS NULL OR generation > 0),
    control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
    expires_at TEXT,
    PRIMARY KEY(project_id,seat_id)
);
CREATE TABLE manual_compact_caller_requests(
    command_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
    binding_json TEXT NOT NULL CHECK(length(CAST(binding_json AS BLOB)) <= 8192)
);
CREATE TABLE missions(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    goal TEXT,
    done_condition TEXT,
    UNIQUE(project_id,id)
);
CREATE TABLE owner_leases(
    seat_id TEXT PRIMARY KEY,
    generation INTEGER NOT NULL CHECK(generation > 0),
    holder TEXT NOT NULL,
    expires_at TEXT NOT NULL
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
    manifest_hash TEXT
);
CREATE TABLE project_mutation_history(
    seat_id TEXT PRIMARY KEY,
    has_evicted_history INTEGER NOT NULL CHECK(has_evicted_history IN (0,1))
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
    created_at TEXT,
    root TEXT,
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
    state TEXT NOT NULL CHECK(state IN ('pending','completed','cancelled','handed_off')),
    predecessor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED,
    successor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED,
    version INTEGER NOT NULL DEFAULT 1,
    blocked_reason TEXT,
    handoff_context_json TEXT
);
CREATE TABLE receipts(
    command_id TEXT PRIMARY KEY,
    payload_hash TEXT NOT NULL,
    receipt_json TEXT NOT NULL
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
CREATE TABLE routine_revisions(
    project_id TEXT NOT NULL,
    routine_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    definition_json TEXT NOT NULL,
    changed_at TEXT NOT NULL,
    change_kind TEXT NOT NULL CHECK(change_kind IN ('created','revision_created')),
    PRIMARY KEY(project_id,routine_id,revision),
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
    project_id TEXT NOT NULL REFERENCES projects(id),
    task_id TEXT NOT NULL REFERENCES tasks(id),
    context_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('running','interrupted','completed','failed','cancelled','uncertain')),
    owner_seat TEXT NOT NULL,
    owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
    source_queue_item_id TEXT REFERENCES queue_items(id),
    current_attempt_id TEXT,
    human_control_revision INTEGER NOT NULL DEFAULT 0 CHECK(human_control_revision >= 0),
    UNIQUE(project_id,id)
);
CREATE TABLE seat_control_sessions(
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL REFERENCES seats(id),
    request_id TEXT NOT NULL,
    expected_generation INTEGER CHECK(expected_generation IS NULL OR expected_generation > 0),
    control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
    holder TEXT NOT NULL,
    runtime_epoch TEXT NOT NULL,
    actor_json TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('pending','blocked','acquired','released')),
    reason TEXT CHECK(reason IS NULL OR reason IN ('delivery_in_flight','execution_in_flight','uncancellable_operation','stale_generation','store_unavailable','unsupported_operation')),
    lease_hash TEXT,
    PRIMARY KEY(project_id,seat_id),
    CHECK((outcome='acquired' AND lease_hash IS NOT NULL) OR (outcome!='acquired' AND lease_hash IS NULL))
);
CREATE TABLE seat_delivery_controls(
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL REFERENCES seats(id),
    desired_policy TEXT CHECK(desired_policy IS NULL OR desired_policy IN ('automatic','paused')),
    control_revision INTEGER NOT NULL DEFAULT 0 CHECK(control_revision >= 0),
    PRIMARY KEY(project_id,seat_id)
);
CREATE TABLE seat_lifecycle(
    project_id TEXT NOT NULL REFERENCES projects(id),
    seat_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('awake','idle_pending','dormant')),
    last_activity_utc TEXT NOT NULL,
    source_revision TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    PRIMARY KEY(project_id,seat_id)
);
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
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    role TEXT NOT NULL,
    created_at TEXT NOT NULL,
    pod_id TEXT REFERENCES pods(id),
    model_route_current_json TEXT,
    model_route_pending_json TEXT,
    model_route_revision INTEGER NOT NULL DEFAULT 0 CHECK(model_route_revision >= 0),
    model_route_outcome TEXT CHECK(model_route_outcome IS NULL OR model_route_outcome IN ('applied','pending','superseded','cleared','failed')),
    working_directory_revision INTEGER NOT NULL DEFAULT 0 CHECK(working_directory_revision >= 0),
    working_directory_path TEXT
);
CREATE TABLE slices(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    mission_id TEXT NOT NULL,
    name TEXT NOT NULL,
    UNIQUE(project_id,mission_id,id),
    FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id)
);
CREATE TABLE staged_writes(
    command_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    root_identity TEXT NOT NULL,
    run_id TEXT NOT NULL REFERENCES runs(id),
    path TEXT NOT NULL,
    expected_hash TEXT,
    new_hash TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','settled')),
    status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
    observed_hash TEXT,
    conflict_reason TEXT CHECK(conflict_reason IN ('target_changed','post_install_hash_mismatch','project_root_changed','source_revision_changed')),
    undo_unavailable_round_id INTEGER REFERENCES project_mutation_rounds(id),
    source_entity_kind TEXT CHECK(source_entity_kind IS NULL OR source_entity_kind='seat'),
    source_entity_id TEXT,
    FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id),
    CHECK((source_entity_kind IS NULL AND source_entity_id IS NULL) OR (source_entity_kind='seat' AND source_entity_id IS NOT NULL))
);
CREATE TABLE tasks(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL
);
CREATE TABLE tool_call_no_dispatch(
    project_id TEXT NOT NULL REFERENCES projects(id),
    run_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    call_id TEXT NOT NULL,
    category_json TEXT NOT NULL,
    outcome_json TEXT NOT NULL,
    event_cursor INTEGER NOT NULL UNIQUE REFERENCES events(cursor),
    PRIMARY KEY(project_id,run_id,attempt_id,call_id),
    FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
);
CREATE TABLE transcripts(
    run_id TEXT NOT NULL REFERENCES runs(id),
    sequence INTEGER NOT NULL CHECK(sequence >= 0),
    artifact_json TEXT NOT NULL,
    PRIMARY KEY(run_id,sequence)
);
CREATE TABLE usage_records(
    run_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    report_key TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    PRIMARY KEY(run_id,attempt_id,report_key),
    FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
);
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
CREATE TABLE wake_claims(
    project_id TEXT NOT NULL REFERENCES projects(id),
    wake_id TEXT NOT NULL REFERENCES wake_intents(id),
    command_id TEXT NOT NULL,
    seat_id TEXT NOT NULL,
    holder TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK(generation > 0),
    expires_at TEXT NOT NULL,
    PRIMARY KEY(project_id,wake_id)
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
    source_attempt_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    reason TEXT NOT NULL,
    actor_json TEXT NOT NULL,
    declared_at TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    FOREIGN KEY(source_run_id,source_attempt_id) REFERENCES attempts(run_id,attempt_id)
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
    source_run_id TEXT NOT NULL REFERENCES runs(id),
    source_attempt_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    result TEXT NOT NULL,
    actor_json TEXT NOT NULL,
    declared_at TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    FOREIGN KEY(source_run_id,source_attempt_id) REFERENCES attempts(run_id,attempt_id)
);
CREATE INDEX context_compaction_invalidations_by_command ON context_compaction_checkpoint_invalidations(command_id);
CREATE INDEX decision_snapshots_by_inbox ON decision_snapshots(project_id,state,urgency,created_at,decision_id,cursor);
CREATE INDEX decision_snapshots_by_project_cursor ON decision_snapshots(project_id,cursor,decision_id);
CREATE INDEX effects_by_run_state ON effects(run_id,state);
CREATE INDEX events_by_project_cursor ON events(project_id,cursor);
CREATE INDEX held_deliveries_by_project_seat_sequence ON held_deliveries(project_id,seat_id,sequence);
CREATE INDEX manual_compact_caller_requests_by_seat ON manual_compact_caller_requests(project_id,seat_id,command_id);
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
CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);
CREATE INDEX user_model_sources_by_registration ON user_model_sources(model_id,registered_revision,source_id);
CREATE TRIGGER blocked_run_resumes_reject_generic_attempts
BEFORE INSERT ON attempts
WHEN EXISTS(SELECT 1 FROM blocked_run_resumes WHERE run_id=NEW.run_id)
BEGIN
    SELECT RAISE(ABORT, 'blocked run requires explicit safe admission');
END;
