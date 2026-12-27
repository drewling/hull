CREATE TABLE decisions(
    project_id TEXT REFERENCES projects(id),
    decision_id TEXT PRIMARY KEY,
    requester_seat_id TEXT NOT NULL REFERENCES seats(id),
    source_run_id TEXT REFERENCES runs(id),
    source_attempt INTEGER CHECK(source_attempt IS NULL OR source_attempt > 0),
    source_message_id TEXT,
    source_call_id TEXT,
    urgency TEXT NOT NULL CHECK(urgency IN ('urgent','normal')),
    created_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('open','answered','cancelled')),
    revision INTEGER NOT NULL CHECK(revision > 0),
    mission_id TEXT,
    origin_task_id TEXT,
    blocked_json TEXT NOT NULL CHECK(json_valid(blocked_json)),
    question_kind TEXT NOT NULL,
    question TEXT NOT NULL,
    response_options_json TEXT NOT NULL CHECK(json_valid(response_options_json)),
    evidence_json TEXT NOT NULL CHECK(json_valid(evidence_json)),
    proposal_json TEXT CHECK(proposal_json IS NULL OR json_valid(proposal_json)),
    review_links_json TEXT NOT NULL CHECK(json_valid(review_links_json)),
    blocker_task_id TEXT,
    blocker_owner_id TEXT,
    away_triage_json TEXT CHECK(away_triage_json IS NULL OR json_valid(away_triage_json)),
    ambiguous_triage_json TEXT NOT NULL CHECK(json_valid(ambiguous_triage_json)),
    answer_command_json TEXT CHECK(answer_command_json IS NULL OR json_valid(answer_command_json)),
    about_seat_id TEXT,
    -- Why an answer will never reach the seat that asked.
    continuation_stop TEXT CHECK(continuation_stop IS NULL OR continuation_stop IN ('attempts_exhausted','cancelled','source_interrupted')),
    CHECK((blocker_task_id IS NULL)=(blocker_owner_id IS NULL)),
    CHECK(project_id IS NOT NULL OR mission_id IS NULL),
    FOREIGN KEY(source_run_id,source_message_id) REFERENCES transcripts(run_id,message_id),
    CHECK((source_run_id IS NULL AND source_attempt IS NULL AND source_message_id IS NULL AND source_call_id IS NULL)
       OR (source_run_id IS NOT NULL AND source_attempt IS NOT NULL AND ((source_message_id IS NULL AND source_call_id IS NULL) OR (source_message_id IS NOT NULL AND source_call_id IS NOT NULL))))
);
CREATE UNIQUE INDEX decisions_by_source_call ON decisions(source_run_id,source_call_id) WHERE source_call_id IS NOT NULL;
CREATE TABLE missions(
    retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1)),
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    goal TEXT,
    done_condition TEXT,
    UNIQUE(project_id,id)
);
-- GOAL 19: a message to a seat survives a crash until it is handed to the seat's turn.
CREATE TABLE pending_messages(
    claimed_run TEXT REFERENCES runs(id),
    id TEXT PRIMARY KEY,
    seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id),
    from_seat TEXT NOT NULL,
    -- The sender may be deleted before this queued reply reaches its recipient.
    from_name TEXT,
    text TEXT NOT NULL,
    display_text TEXT,
    created_at TEXT NOT NULL,
    -- The user's own message with its files, for one typed while its seat was busy.
    message_json TEXT,
    -- Information read without creating work, already framed in message_json.
    is_notice INTEGER NOT NULL DEFAULT 0 CHECK(is_notice IN (0,1)),
    -- A finished command's result or an answered question, the run it continues and the question.
    context TEXT,
    continues_run TEXT REFERENCES runs(id),
    decision_id TEXT
);
-- A command a seat left running to wake it, and how it ended.
CREATE TABLE commands(
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    task_id TEXT REFERENCES tasks(id),
    running INTEGER NOT NULL DEFAULT 1 CHECK(running IN (0,1)),
    result TEXT,
    message_id TEXT
);
CREATE INDEX commands_running ON commands(task_id) WHERE running;
CREATE INDEX commands_by_run ON commands(run_id);
CREATE TABLE pods(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE(project_id,name)
);
CREATE TABLE projects(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    root TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0 CHECK(sort_order >= 0),
    archived_at TEXT,
    lead_state TEXT NOT NULL DEFAULT 'uninitialized' CHECK(lead_state IN ('uninitialized','designated')),
    lead_seat_id TEXT REFERENCES seats(id),
    team_file_hash TEXT,
    CHECK((lead_state='designated' AND lead_seat_id IS NOT NULL) OR (lead_state='uninitialized' AND lead_seat_id IS NULL))
);
-- GOAL 14: folders a project spans besides its registered root, named by their last component.
CREATE TABLE project_folders(
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    root TEXT NOT NULL,
    sort_order INTEGER NOT NULL CHECK(sort_order >= 0),
    PRIMARY KEY(project_id,name)
);
CREATE TABLE settings(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    away INTEGER NOT NULL CHECK(away IN (0,1)),
    current_interval TEXT,
    revision INTEGER NOT NULL CHECK(revision>0),
    CHECK((away=0 AND current_interval IS NULL) OR (away=1 AND current_interval IS NOT NULL))
);
INSERT INTO settings(singleton,away,current_interval,revision) VALUES(1,0,NULL,1);
-- GOAL 9: compact activity for Away briefings and history, never a state mirror.
CREATE TABLE activity(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id),
    seat_id TEXT REFERENCES seats(id),
    kind TEXT NOT NULL CHECK(kind IN ('run_failed','run_interrupted','decision_opened','decision_answered','decision_cancelled','work_blocked','work_unblocked','work_completed','work_cancelled')),
    ref_id TEXT NOT NULL,
    summary_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(summary_json))
);
CREATE INDEX activity_by_project_id ON activity(project_id,id);
CREATE INDEX activity_by_project_reference ON activity(project_id,ref_id,id);
CREATE TABLE away_intervals(
    id TEXT PRIMARY KEY,
    started_at TEXT NOT NULL,
    start_activity_id INTEGER NOT NULL DEFAULT 0 CHECK(start_activity_id>=0),
    start_revision INTEGER NOT NULL,
    blockers_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(blockers_json) AND json_type(blockers_json)='array'),
    ended_at TEXT,
    end_activity_id INTEGER CHECK(end_activity_id IS NULL OR end_activity_id>=0),
    end_revision INTEGER,
    CHECK((ended_at IS NULL AND end_activity_id IS NULL AND end_revision IS NULL) OR
          (ended_at IS NOT NULL AND end_activity_id IS NOT NULL AND end_revision IS NOT NULL))
);
CREATE TABLE routine_occurrences(
    project_id TEXT NOT NULL REFERENCES projects(id),
    occurrence_id TEXT NOT NULL UNIQUE,
    routine_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    occurrence_key_json TEXT NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('pending','running','interrupted','completed','cancelled','failed')),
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
    source_task_id TEXT REFERENCES tasks(id),
    -- Left out of its seat's chat after a rewind to an earlier message; kept for usage and work records.
    rewound INTEGER NOT NULL DEFAULT 0 CHECK(rewound IN (0,1)),
    -- A message the user typed while the seat was busy joined this turn, so it answers the user.
    user_joined INTEGER NOT NULL DEFAULT 0 CHECK(user_joined IN (0,1)),
    -- The run whose command or question this one continues, and the answer that started it.
    continues_run TEXT REFERENCES runs(id),
    answer_context TEXT,
    UNIQUE(project_id,id),
    CHECK((project_id IS NULL)=(task_id IS NULL))
);
CREATE UNIQUE INDEX one_running_run_per_seat ON runs(seat_id) WHERE state='running';
CREATE TABLE seats(
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id),
    name TEXT NOT NULL,
    role TEXT NOT NULL,
    icon TEXT,
    role_prompt TEXT,
    -- A brief from the creating lead, delivered once with the seat's first assigned task.
    first_brief TEXT,
    created_at TEXT NOT NULL,
    pod_id TEXT REFERENCES pods(id),
    model_route_current_json TEXT,
    working_directory_path TEXT,
    -- GOAL 19: the seat's own Git worktree (absolute path); NULL works in the project root.
    checkout_path TEXT,
    context_start_id INTEGER NOT NULL DEFAULT 0,
    max_rounds INTEGER CHECK(max_rounds IS NULL OR max_rounds >= 0),
    todo_revision INTEGER NOT NULL DEFAULT 0 CHECK(todo_revision >= 0),
    todo_items_json TEXT NOT NULL DEFAULT '[]',
    todo_source_task_id TEXT REFERENCES tasks(id),
    todo_source_run_id TEXT REFERENCES runs(id),
    context_reading_after INTEGER NOT NULL DEFAULT 0,
    -- A reply to the user that they have not seen in this seat's chat.
    unread_reply TEXT CHECK(unread_reply IN ('reply','failed'))
);
CREATE UNIQUE INDEX one_hull_lead ON seats(role) WHERE project_id IS NULL AND role='lead';
CREATE TABLE chat_resets(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
    requested_by TEXT NOT NULL,
    requester_name TEXT NOT NULL,
    reason TEXT NOT NULL,
    requested_at TEXT NOT NULL,
    -- Set when the request takes effect: the run that started fresh, where the seat's context now
    -- begins, and where the chat the user sees still begins.
    first_run TEXT,
    context_start INTEGER,
    shown_from INTEGER
);
CREATE INDEX chat_resets_by_seat ON chat_resets(seat_id,id);
CREATE TABLE tasks(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL,
    accepted_at TEXT,
    delivery_requested INTEGER NOT NULL DEFAULT 0 CHECK(delivery_requested IN (0,1)),
    owner TEXT,
    -- The seat whose message created this task; its final answer goes back to it.
    requester_seat TEXT,
    -- The sender's run, whose work the answer resumes when the request holds none.
    requester_run TEXT REFERENCES runs(id),
    -- The requester's work this request was sent for, which stays open until the answer is back.
    parent TEXT,
    -- A request's one status, NULL when nobody is owed an answer.
    status TEXT CHECK(status IN ('waiting','working','answered','failed','stopped')),
    -- The request's answer; a message delivers it once, naming itself in reply_message_id.
    reply TEXT,
    -- The first assignment of the chain this one revises; Delivered shows only a chain's latest.
    revision_root TEXT REFERENCES tasks(id),
    reply_message_id TEXT,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','completed','cancelled')),
    blocked_reason TEXT,
    mission_id TEXT,
    outcome TEXT,
    done_condition TEXT,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    input_json TEXT,
    evidence_json TEXT NOT NULL DEFAULT '[]',
    outcome_revision INTEGER CHECK(outcome_revision IS NULL OR outcome_revision > 0),
    outcome_source_task_id TEXT REFERENCES tasks(id),
    outcome_result TEXT,
    outcome_path_context TEXT,
    outcome_actor_json TEXT,
    outcome_declared_at TEXT,
    cancellation_source_task_id TEXT REFERENCES tasks(id),
    cancellation_source_run_id TEXT REFERENCES runs(id),
    cancellation_source_attempt INTEGER CHECK(cancellation_source_attempt IS NULL OR cancellation_source_attempt > 0),
    cancellation_revision INTEGER CHECK(cancellation_revision IS NULL OR cancellation_revision > 0),
    cancellation_reason TEXT,
    cancellation_actor_json TEXT,
    cancellation_declared_at TEXT,
    FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id),
    CHECK(json_valid(evidence_json)),
    CHECK(outcome IS NULL OR input_json IS NOT NULL),
    CHECK((outcome_revision IS NULL AND outcome_source_task_id IS NULL AND outcome_result IS NULL AND outcome_actor_json IS NULL AND outcome_declared_at IS NULL ) OR (outcome_revision IS NOT NULL AND outcome_source_task_id IS NOT NULL AND outcome_result IS NOT NULL AND outcome_actor_json IS NOT NULL AND outcome_declared_at IS NOT NULL )),
    CHECK((cancellation_revision IS NULL AND cancellation_source_task_id IS NULL AND cancellation_source_run_id IS NULL AND cancellation_source_attempt IS NULL AND cancellation_reason IS NULL AND cancellation_actor_json IS NULL AND cancellation_declared_at IS NULL ) OR (cancellation_revision IS NOT NULL AND cancellation_source_task_id IS NOT NULL AND cancellation_source_run_id IS NOT NULL AND cancellation_source_attempt IS NOT NULL AND cancellation_reason IS NOT NULL AND cancellation_actor_json IS NOT NULL AND cancellation_declared_at IS NOT NULL ))
);
CREATE TABLE task_outcome_evidence(
    task_id TEXT NOT NULL REFERENCES tasks(id),
    kind TEXT NOT NULL CHECK(kind IN ('completion','cancellation')),
    ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
    artifact_json TEXT NOT NULL CHECK(json_valid(artifact_json)),
    PRIMARY KEY(task_id,kind,ordinal)
) WITHOUT ROWID;
CREATE TABLE run_final_replies(
    run_id TEXT PRIMARY KEY REFERENCES runs(id),
    message_id TEXT NOT NULL,
    text TEXT NOT NULL CHECK(trim(text) <> '')
);
CREATE TABLE transcripts(
    id INTEGER PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    sequence INTEGER NOT NULL CHECK(sequence >= 0),
    attempt INTEGER NOT NULL CHECK(attempt > 0),
    message_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    -- Message JSON may include the folders its relative links resolve against.
    message_json TEXT NOT NULL,
    -- Left out of the chat after a rewind; its sequence may be reused by a later message.
    rewound INTEGER NOT NULL DEFAULT 0 CHECK(rewound IN (0,1)),
    UNIQUE(run_id,message_id)
);
CREATE UNIQUE INDEX transcripts_visible_sequence ON transcripts(run_id,sequence) WHERE rewound=0;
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
    at TEXT NOT NULL,
    reported_cache_read INTEGER CHECK(reported_cache_read IS NULL OR reported_cache_read >= 0),
    reported_cache_write INTEGER CHECK(reported_cache_write IS NULL OR reported_cache_write >= 0),
    context_total INTEGER CHECK(context_total IS NULL OR context_total >= 0)
);
CREATE INDEX usage_by_project ON usage(project_id);
CREATE INDEX usage_context_readings ON usage(seat_id,id) WHERE context_total IS NOT NULL;
CREATE TABLE user_profile(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    text TEXT NOT NULL,
    previous_text TEXT,
    learning_enabled INTEGER NOT NULL CHECK(learning_enabled IN (0,1)),
    rewrite_required INTEGER NOT NULL CHECK(rewrite_required IN (0,1)),
    new_evidence_count INTEGER NOT NULL CHECK(new_evidence_count>=0),
    forget_rebuild_required INTEGER NOT NULL CHECK(forget_rebuild_required IN (0,1)),
    revision INTEGER NOT NULL CHECK(revision>=0)
);
INSERT INTO user_profile(singleton,text,previous_text,learning_enabled,rewrite_required,new_evidence_count,forget_rebuild_required,revision) VALUES(1,'',NULL,1,0,0,0,0);
CREATE TABLE user_profile_evidence(
    id TEXT PRIMARY KEY,
    source_json TEXT NOT NULL,
    text TEXT NOT NULL,
    at TEXT NOT NULL
);
CREATE TABLE wake_intents(
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id),
    task_id TEXT REFERENCES tasks(id),
    target_seat TEXT NOT NULL,
    decision_id TEXT REFERENCES decisions(decision_id),
    source_run_id TEXT REFERENCES runs(id),
    delivered_run_id TEXT UNIQUE REFERENCES runs(id),
    state TEXT NOT NULL CHECK(state IN ('pending','delivered')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_failure TEXT CHECK(last_failure IS NULL OR last_failure IN ('transient','target_unavailable','stale_owner','cancelled')),
    revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0),
    stop_reason TEXT CHECK(stop_reason IS NULL OR stop_reason IN ('attempts_exhausted','cancelled','source_interrupted')),
    continuation_context TEXT,
    -- A shell completion is tied to its source command rather than a decision. The unique
    -- command id makes persisting a completion idempotent after a transient store failure.
    shell_task_id TEXT UNIQUE,
    CHECK((project_id IS NOT NULL AND task_id IS NOT NULL) OR (task_id IS NULL AND decision_id IS NOT NULL AND source_run_id IS NOT NULL) OR (shell_task_id IS NOT NULL AND source_run_id IS NOT NULL))
);
CREATE UNIQUE INDEX wake_by_decision ON wake_intents(decision_id) WHERE decision_id IS NOT NULL;
CREATE INDEX decisions_by_inbox ON decisions(project_id,state,urgency,created_at,decision_id);
CREATE INDEX decisions_by_project_state ON decisions(project_id,state,created_at,decision_id);
CREATE INDEX tasks_by_parent ON tasks(parent) WHERE parent IS NOT NULL;
CREATE INDEX tasks_by_owner_working ON tasks(owner) WHERE status='working';
CREATE INDEX tasks_by_owed_reply ON tasks(status) WHERE reply IS NOT NULL AND reply_message_id IS NULL;
CREATE TRIGGER waiting_request_stops_with_its_work AFTER UPDATE OF state ON tasks
    WHEN NEW.state='cancelled' AND NEW.status='waiting'
BEGIN
    UPDATE tasks SET status='stopped' WHERE id=NEW.id;
END;
CREATE INDEX tasks_by_project_owner_state ON tasks(project_id,owner,state,id);
CREATE INDEX tasks_by_project_id ON tasks(project_id,id);
CREATE INDEX pods_by_project_created ON pods(project_id,created_at,id);
CREATE INDEX projects_by_archive_order ON projects(archived_at,sort_order,id);
CREATE INDEX routine_occurrences_by_routine_created ON routine_occurrences(project_id,routine_id,created_at,occurrence_id);
CREATE INDEX routine_occurrences_by_run ON routine_occurrences(project_id,json_extract(occurrence_json,'$.run'));
CREATE INDEX routine_occurrences_by_task ON routine_occurrences(project_id,json_extract(occurrence_json,'$.task'));
CREATE INDEX routine_occurrences_by_wake ON routine_occurrences(project_id,json_extract(occurrence_json,'$.wake'));
CREATE INDEX routines_by_project_updated ON routines(project_id,deleted_at,updated_at,routine_id);
CREATE INDEX runs_by_project_state ON runs(project_id,state);
CREATE INDEX runs_by_task_seat ON runs(task_id,seat_id);
CREATE INDEX runs_by_started_at ON runs(started_at);
CREATE INDEX transcripts_by_message_id ON transcripts(message_id);
CREATE INDEX transcripts_by_created_at ON transcripts(created_at);
CREATE INDEX seats_by_project_created ON seats(project_id,created_at,id);
CREATE INDEX seats_by_project_pod ON seats(project_id,pod_id,created_at,id);
CREATE TABLE composer_drafts(
    seat_id TEXT PRIMARY KEY REFERENCES seats(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    schedule INTEGER NOT NULL CHECK(schedule IN (0,1)),
    token_start INTEGER,
    token_end INTEGER,
    CHECK((token_start IS NULL) = (token_end IS NULL)),
    CHECK(token_start IS NULL OR (token_start >= 0 AND token_end >= token_start))
);
CREATE TABLE work_dismissals(
    scope_id TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    work_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    kind TEXT NOT NULL CHECK(kind IN ('inbox','delivered')),
    CHECK((scope_id = 'host' AND project_id IS NULL) OR (scope_id <> 'host' AND project_id IS NOT NULL)),
    PRIMARY KEY(scope_id,work_id,revision,kind)
);
