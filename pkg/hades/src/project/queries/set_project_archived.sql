UPDATE projects AS project SET archived = ?2
WHERE project.id = ?1 AND project.machine_kind = 'user_repository'
  AND (?2 = 0 OR project.archived = 1 OR (
      NOT EXISTS (
          SELECT 1 FROM tickets t
          LEFT JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = t.current_stage
          WHERE t.project_id = project.id AND t.history_only = 0
            AND (json_type(t.state, '$.cancelling') = 'object'
                 OR (t.state = '"active"' AND (s.child_flow_id IS NOT NULL OR s.status = '"running"')))
      )
      AND NOT EXISTS (
          SELECT 1 FROM ticket_merge_back m JOIN tickets t ON t.id = m.ticket_id
          WHERE t.project_id = project.id AND t.state = '"active"' AND m.state IN ('pending', 'running', 'verified')
      )
      AND NOT EXISTS (
          SELECT 1 FROM project_tasks task
          JOIN workspace_roots root ON json_extract(root.record_json, '$.flow_id') = task.flow_id
          WHERE task.project_id = project.id
            AND NOT EXISTS (SELECT 1 FROM workspace_finished_evidence e WHERE e.execution_id = root.execution_id)
      )
  ));
