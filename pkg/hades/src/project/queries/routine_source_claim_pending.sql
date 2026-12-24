SELECT source_kind, receiving_machine_id, source_id, event_id, routine_id,
    state, execution_id, reason_class, created_at, updated_at
FROM routine_source_claims WHERE state = 'pending';
