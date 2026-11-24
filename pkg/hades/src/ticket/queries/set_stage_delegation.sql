UPDATE ticket_stages SET delegation_id = ?3
WHERE ticket_id = ?1 AND stage_number = ?2 AND delegation_id IS NULL AND child_flow_id = ?4;
