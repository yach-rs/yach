INSERT INTO ticket_review_attempts (
    ticket_id, stage_number, execution_id, purpose, member_key, attempt_number,
    status, managed_flow_id, node_id, flow_definition_json, request_correlation,
    created_at, updated_at
)
SELECT ?1, ?2, ?3, 'agent_review', ?4,
    COALESCE((SELECT MAX(attempt_number) FROM ticket_review_attempts
        WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
          AND purpose = 'agent_review' AND member_key = ?4), 0) + 1,
    'pending', ?5, ?6, ?7, ?5, unixepoch(), unixepoch()
WHERE NOT EXISTS (
    SELECT 1 FROM ticket_review_attempts
    WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
      AND purpose = 'agent_review' AND member_key = ?4
      AND status NOT IN ('superseded', 'closed', 'answered', 'expired')
)
AND NOT EXISTS (
    SELECT 1 FROM gate_votes
    WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
      AND identity_kind = 'agent'
      AND agent_provider = json_extract(substr(?4, 7), '$[0]')
      AND agent_name = json_extract(substr(?4, 7), '$[1]')
)
ON CONFLICT DO NOTHING;
