SELECT d.*, EXISTS (SELECT 1 FROM work_dismissals w
                    WHERE w.scope_id=d.project_id AND w.work_id=d.decision_id
                      AND w.revision=d.revision AND w.kind='inbox') AS set_aside
FROM decisions d
WHERE d.project_id=?1 AND d.state=?2 AND d.urgency=?3
  AND (d.created_at,d.decision_id)>(COALESCE(?4,''),COALESCE(?5,''))
ORDER BY d.created_at,d.decision_id LIMIT ?6
