UPDATE ticket_stages SET launch_failure = NULL
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id = ?3 AND execution_id = ?4
  AND launch_failure = ?5;
