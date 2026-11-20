UPDATE publishing_shared_intents SET phase = ?1, revision = revision + 1
WHERE operation_id = ?2 AND revision = ?3 AND phase = ?4
  AND (?1 <> 'submission_started' OR (event_id IS NOT NULL AND signed_bytes IS NOT NULL
       AND EXISTS (SELECT 1 FROM publishing_operations WHERE id = ?2 AND status = 'running')));
