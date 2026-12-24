UPDATE routine_source_projections SET state = 'released', cutover_pending_owner = NULL
WHERE source_kind = ?1 AND receiving_machine_id = ?2 AND source_id = ?3 AND routine_id = ?4;
