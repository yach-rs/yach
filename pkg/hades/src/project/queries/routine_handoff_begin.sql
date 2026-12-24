UPDATE project_tasks SET handoff_target = ?3, handoff_generation = fence_generation + 1,
    handoff_attempts = 0, handoff_next_at = NULL, handoff_payload_json = NULL, handoff_prepared_revision = NULL
WHERE project_id = ?1 AND flow_id = ?2 AND owner_machine = ?4 AND handoff_target IS NULL;
