INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, fence_generation, adopt_state, event_selector, source_binding, source_activation)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'adopting', ?7, ?8, ?9)
ON CONFLICT(flow_id) DO UPDATE SET name = excluded.name, schedule = excluded.schedule,
    trigger_id = excluded.trigger_id, fence_generation = excluded.fence_generation, adopt_state = 'adopting', event_selector = excluded.event_selector, source_binding = excluded.source_binding, source_activation = excluded.source_activation,
    owner_machine = NULL, handoff_target = NULL, handoff_generation = NULL, handoff_attempts = NULL,
    handoff_next_at = NULL, handoff_payload_json = NULL, handoff_prepared_revision = NULL
WHERE project_tasks.project_id = excluded.project_id AND project_tasks.fence_generation <= excluded.fence_generation
