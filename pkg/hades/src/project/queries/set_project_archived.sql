-- Keep the guards flat: deeply nested expressions overflow the parser's worker stack.
WITH archive_blockers AS (
    SELECT 1 FROM tickets
    WHERE project_id = ?1 AND history_only = 0 AND json_type(state, '$.cancelling') = 'object'
    UNION ALL
    SELECT 1 FROM tickets t
    JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = t.current_stage
    WHERE t.project_id = ?1 AND t.history_only = 0 AND t.state = '"active"'
      AND (s.child_flow_id IS NOT NULL OR s.status = '"running"')
    UNION ALL
    SELECT 1 FROM ticket_merge_back m JOIN tickets t ON t.id = m.ticket_id
    WHERE t.project_id = ?1 AND t.state = '"active"' AND m.state IN ('pending', 'running', 'verified')
    UNION ALL
    SELECT 1 FROM project_tasks task
    JOIN workspace_roots root ON json_extract(root.record_json, '$.flow_id') = task.flow_id
    LEFT JOIN workspace_finished_evidence e ON e.execution_id = root.execution_id
    WHERE task.project_id = ?1 AND e.execution_id IS NULL
)
UPDATE projects SET archived = ?2
WHERE id = ?1 AND machine_kind = 'user_repository'
  AND (?2 = 0 OR archived = 1 OR NOT EXISTS (SELECT 1 FROM archive_blockers));
