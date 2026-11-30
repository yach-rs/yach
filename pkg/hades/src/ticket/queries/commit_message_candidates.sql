SELECT execution_id, flow_id, prep_execution_id
FROM ticket_commit_messages
WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id IS NOT NULL
