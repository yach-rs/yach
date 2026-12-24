SELECT source_kind, receiving_machine_id, source_id, event_id, routine_id,
    state, execution_id, reason_class, created_at, updated_at
FROM routine_source_claims
WHERE source_kind = ?1 AND receiving_machine_id = ?2 AND source_id = ?3
    AND event_id = ?4 AND routine_id = ?5;
