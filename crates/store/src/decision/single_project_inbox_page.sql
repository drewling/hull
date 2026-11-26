SELECT d.* FROM decisions d
WHERE d.project_id=?1 AND d.state=?2 AND d.urgency=?3
  AND (d.created_at,d.decision_id)>(COALESCE(?4,''),COALESCE(?5,''))
  AND (?6 IS NULL OR (?7=1 AND d.current_holder_json=?6) OR (?7=0 AND d.current_holder_json!=?6))
ORDER BY d.created_at,d.decision_id LIMIT ?8
