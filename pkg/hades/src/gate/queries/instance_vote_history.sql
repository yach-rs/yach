SELECT vote_id, ticket_id, stage_number, execution_id, identity_kind, agent_provider, agent_name, decision, reason, discuss_session_id, node_execution_id, request_correlation, recorded_at
FROM gate_votes WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3 ORDER BY seq;
