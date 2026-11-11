UPDATE ticket_stages SET status = ?5
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id = ?3 AND execution_id = ?4
  AND (status = '"running"' OR status = ?5);
