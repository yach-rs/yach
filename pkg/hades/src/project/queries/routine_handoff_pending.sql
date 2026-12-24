SELECT project_id, flow_id, handoff_target, handoff_generation FROM project_tasks
WHERE handoff_target IS NOT NULL AND (handoff_next_at IS NULL OR handoff_next_at <= ?1);
