SELECT run_id FROM remote_build_journal
WHERE role = 'executor' AND identity_frozen = 1
  AND state IN ('refused', 'unconfirmed', 'failed_before_start', 'abandoned')
  AND resource_path IS NOT NULL
ORDER BY created_at, run_id;
