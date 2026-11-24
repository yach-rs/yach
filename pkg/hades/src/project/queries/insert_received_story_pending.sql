INSERT INTO project_received_stories (
    collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
    publication_operation_id, source_execution_id, source_flow_id, descriptor, envelopes,
    last_committed_height, cache_state, pin_name
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', ?11)
ON CONFLICT (collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
             publication_operation_id, source_execution_id)
DO UPDATE SET source_flow_id = excluded.source_flow_id,
              descriptor = excluded.descriptor,
              last_committed_height = excluded.last_committed_height,
              cache_state = 'pending';
