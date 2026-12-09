INSERT INTO preserved_source_staging
    (ticket_id, item_id, execution_id, stage_number, item_kind, state, base, patch_count, location, absence_reason, accepted_at, source)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12
WHERE NOT EXISTS (SELECT 1 FROM preserved_source_purged WHERE ticket_id = ?1)
ON CONFLICT(ticket_id, item_kind, item_id) DO UPDATE SET
    state = excluded.state, location = excluded.location, absence_reason = excluded.absence_reason,
    source = CASE WHEN excluded.item_kind = 'logs'
        THEN COALESCE(preserved_source_staging.source, excluded.source)
        ELSE excluded.source END
WHERE preserved_source_staging.state = 'pending';
