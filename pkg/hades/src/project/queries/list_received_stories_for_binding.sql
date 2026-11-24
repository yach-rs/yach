SELECT descriptor, last_committed_height, cache_state, listed, seen
FROM project_received_stories
WHERE collective_domain_id = ?1
ORDER BY origin_owner_user_id, source_project_id, source_ticket_id, publication_operation_id, source_execution_id;
