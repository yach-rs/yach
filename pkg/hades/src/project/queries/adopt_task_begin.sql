INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, fence_generation, adopt_state)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'adopting')
ON CONFLICT(flow_id) DO UPDATE SET name = excluded.name, schedule = excluded.schedule,
    trigger_id = excluded.trigger_id, fence_generation = excluded.fence_generation, adopt_state = 'adopting',
    owner_machine = NULL, handoff_target = NULL, handoff_generation = NULL, handoff_attempts = NULL,
    handoff_next_at = NULL, handoff_payload_json = NULL
WHERE project_tasks.project_id = excluded.project_id AND project_tasks.fence_generation <= excluded.fence_generation
