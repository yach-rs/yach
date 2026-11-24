INSERT INTO flow_permission_grants (flow_id, permission_set_id, granted)
VALUES (?1, ?2, ?3)
ON CONFLICT(flow_id, permission_set_id) DO UPDATE SET granted = excluded.granted;
