UPDATE project_received_stories SET envelopes = ?1, last_committed_height = ?2, cache_state = 'ready'
WHERE collective_domain_id = ?3 AND origin_owner_user_id = ?4
  AND source_project_id = ?5 AND source_ticket_id = ?6 AND publication_operation_id = ?7
  AND source_execution_id = ?8 AND pin_name = ?9;
