SELECT d.snapshot_json FROM decisions d
WHERE d.project_id=?1 AND d.state=?2 AND d.urgency=?3
  AND (?4 IS NULL OR (?5=1 AND d.current_holder_json=?4) OR (?5=0 AND d.current_holder_json!=?4))
ORDER BY d.created_at,d.decision_id LIMIT ?6
