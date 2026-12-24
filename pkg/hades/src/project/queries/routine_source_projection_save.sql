INSERT INTO routine_source_projections (
    source_kind, receiving_machine_id, source_id, routine_id, source_filter,
    owner_machine_id, definition_revision, high_water_generation, high_water_revision,
    state, cutover_pending_owner, cutover_origin_owner
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
ON CONFLICT(source_kind, receiving_machine_id, source_id, routine_id) DO UPDATE SET
    source_filter = excluded.source_filter,
    owner_machine_id = excluded.owner_machine_id,
    definition_revision = excluded.definition_revision,
    high_water_generation = excluded.high_water_generation,
    high_water_revision = excluded.high_water_revision,
    state = excluded.state,
    cutover_pending_owner = excluded.cutover_pending_owner,
    cutover_origin_owner = excluded.cutover_origin_owner;
