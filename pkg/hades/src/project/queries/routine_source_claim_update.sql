UPDATE routine_source_claims SET state = ?6, execution_id = ?7, reason_class = ?8, updated_at = ?9
WHERE source_kind = ?1 AND receiving_machine_id = ?2 AND source_id = ?3
    AND event_id = ?4 AND routine_id = ?5 AND state = 'pending';
