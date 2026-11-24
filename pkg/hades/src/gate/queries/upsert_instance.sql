INSERT INTO gate_instances (ticket_id, stage_number, project_id, selection_json, flow_id, execution_id, work_completed, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
ON CONFLICT(ticket_id, stage_number) DO UPDATE SET project_id=excluded.project_id, selection_json=excluded.selection_json, flow_id=excluded.flow_id, execution_id=excluded.execution_id, work_completed=excluded.work_completed, updated_at=excluded.updated_at;
