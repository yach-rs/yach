SELECT source_flow_id, descriptor, envelopes, last_committed_height, cache_state, pin_name
FROM project_received_stories
WHERE collective_domain_id = ?1 AND origin_owner_user_id = ?2
  AND source_project_id = ?3 AND source_ticket_id = ?4 AND publication_operation_id = ?5
  AND source_execution_id = ?6;
