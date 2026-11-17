INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running', unixepoch())
ON CONFLICT(id) DO NOTHING;
