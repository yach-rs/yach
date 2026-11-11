INSERT OR IGNORE INTO ticket_interrupted_runs (ticket_id, stage_number, flow_id, execution_id)
VALUES (?1, ?2, ?3, ?4);
