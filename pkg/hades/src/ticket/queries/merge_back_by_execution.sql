SELECT ticket_id, stage_number FROM ticket_merge_back
WHERE flow_id = ?1 AND execution_id = ?2;
