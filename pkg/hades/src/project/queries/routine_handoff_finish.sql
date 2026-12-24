UPDATE project_tasks SET owner_machine = ?3, fence_generation = ?4, handoff_target = NULL,
    handoff_generation = NULL, handoff_attempts = NULL, handoff_next_at = NULL, handoff_payload_json = NULL, handoff_prepared_revision = NULL
WHERE project_id = ?1 AND flow_id = ?2 AND handoff_target = ?3 AND handoff_generation = ?4;
