SELECT source_kind, receiving_machine_id, source_id, routine_id, source_filter,
    owner_machine_id, definition_revision, high_water_generation, high_water_revision,
    state, cutover_pending_owner, cutover_origin_owner
FROM routine_source_projections
WHERE state = 'live'
    AND (?1 IS NULL OR source_kind = ?1)
    AND (?2 IS NULL OR receiving_machine_id = ?2)
    AND (?3 IS NULL OR source_id = ?3)
    AND (?4 IS NULL OR routine_id = ?4);
