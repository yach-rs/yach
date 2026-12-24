SELECT source_kind, receiving_machine_id, source_id, routine_id, source_filter,
    owner_machine_id, definition_revision, high_water_generation, high_water_revision,
    state, cutover_pending_owner, cutover_origin_owner
FROM routine_source_projections
WHERE source_kind = ?1 AND receiving_machine_id = ?2 AND source_id = ?3
    AND routine_id = ?4;
