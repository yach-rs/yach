UPDATE ticket_commit_messages
SET fenced = 1
WHERE ticket_id = ?1 AND stage_number = ?2
RETURNING flow_id;
