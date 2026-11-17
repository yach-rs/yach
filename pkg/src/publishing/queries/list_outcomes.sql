SELECT id, flow_id, flow_node_id, flow_execution_id, project_id, ticket_id, provider, destination, status, result, started_at, finished_at
FROM publishing_operations WHERE ticket_id = ?1 ORDER BY started_at, id;
