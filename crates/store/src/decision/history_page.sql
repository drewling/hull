SELECT id,at,kind,json_extract(summary_json,'$.answer_label'),json_extract(summary_json,'$.reason') FROM activity WHERE project_id IS ?1 AND ref_id=?2 AND kind LIKE 'decision_%' AND id<=COALESCE(?3,9223372036854775807) ORDER BY id DESC
LIMIT CASE WHEN EXISTS (
    SELECT 1 FROM decisions WHERE project_id IS ?1 AND decision_id=?2
) THEN ?4 ELSE 0 END
