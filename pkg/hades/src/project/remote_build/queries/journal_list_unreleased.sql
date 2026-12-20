SELECT run_id FROM remote_build_journal
WHERE role = 'executor' AND identity_frozen = 1 AND state = 'finished'
  AND (resource_path IS NOT NULL OR staged_length != 0 OR staged_digest IS NOT NULL) AND updated_at < ?1
ORDER BY updated_at, run_id;
