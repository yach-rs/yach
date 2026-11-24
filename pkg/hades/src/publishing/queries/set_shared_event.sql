UPDATE publishing_shared_intents SET event_id = ?1, signed_bytes = ?2, revision = revision + 1
WHERE operation_id = ?3 AND revision = ?4 AND phase = 'wraps_staged'
  AND (event_id IS NULL OR (event_id = ?1 AND signed_bytes = ?2));
