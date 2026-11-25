UPDATE project_tasks SET handoff_attempts = -1 - handoff_attempts, handoff_next_at = NULL, handoff_payload_json = ?5
WHERE project_id = ?1 AND flow_id = ?2 AND handoff_target = ?3 AND handoff_generation = ?4 AND handoff_attempts >= 0 AND handoff_payload_json IS NULL;
