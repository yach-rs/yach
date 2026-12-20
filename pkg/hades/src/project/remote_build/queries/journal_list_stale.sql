SELECT run_id FROM remote_build_journal
WHERE role = 'executor' AND identity_frozen = 0
  AND state IN ('staging', 'prepared') AND progress_at < ?1
ORDER BY progress_at, run_id;
