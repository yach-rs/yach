INSERT INTO ticket_build_grants (project_id, set_work_item_id, phase_flow_id, build_work_item_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING;
