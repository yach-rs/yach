INSERT INTO routine_source_claims (
    source_kind, receiving_machine_id, source_id, event_id, routine_id,
    state, execution_id, reason_class, created_at, updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', NULL, NULL, ?6, ?6)
ON CONFLICT(source_kind, receiving_machine_id, source_id, event_id, routine_id) DO UPDATE SET
    state = 'pending', execution_id = NULL, reason_class = NULL, updated_at = excluded.updated_at
WHERE routine_source_claims.state IN ('not_admitted', 'not_delivered');
