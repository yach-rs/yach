UPDATE ticket_stages SET child_flow_id = ?3, known_base_commit = ?6
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id IS NULL
  AND status = '"upcoming"' AND (CASE WHEN json_valid(definition) THEN json_remove(definition, '$.stage.stage.permissionSetIds') ELSE definition END) = ?4 AND placement_machine = ?5
   AND EXISTS (SELECT 1 FROM tickets t WHERE t.id = ?1 AND t.current_stage = ?2 AND t.state = '"active"'
       AND NOT EXISTS (SELECT 1 FROM projects p WHERE p.id = t.project_id AND p.archived = 1));
