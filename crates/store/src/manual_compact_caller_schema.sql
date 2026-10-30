CREATE TABLE manual_compact_caller_requests (
    command_id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
    binding_json TEXT NOT NULL CHECK(length(CAST(binding_json AS BLOB)) <= 8192)
);
CREATE INDEX manual_compact_caller_requests_by_seat
    ON manual_compact_caller_requests(project_id, seat_id, command_id);
