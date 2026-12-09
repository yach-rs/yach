SELECT item_id, execution_id, stage_number, item_kind, state, base, patch_count, location, absence_reason, accepted_at, source
FROM preserved_source_staging WHERE ticket_id = ?1 AND (?2 IS NULL OR execution_id = ?2)
ORDER BY stage_number, item_kind, item_id;
