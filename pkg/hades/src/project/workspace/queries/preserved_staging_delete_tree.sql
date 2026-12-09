UPDATE preserved_source_staging
SET state = 'absent', absence_reason = 'superseded', location = NULL
WHERE ticket_id = ?1 AND item_kind = 'tree'
  AND NOT (state = 'absent' AND absence_reason = 'superseded');
