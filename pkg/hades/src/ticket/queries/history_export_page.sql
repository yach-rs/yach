SELECT id, history_only, history_snapshot
FROM tickets
WHERE project_id = ?1
  AND (?2 IS NULL OR id > ?2)
  AND json_type(state, '$.closed') IS NOT NULL
ORDER BY id
LIMIT ?3;
