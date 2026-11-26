SELECT project_id, set_work_item_id, phase_flow_id, build_work_item_id, created_at FROM ticket_build_grants WHERE project_id = ?1 ORDER BY set_work_item_id, phase_flow_id, build_work_item_id;
