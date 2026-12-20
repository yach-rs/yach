SELECT run_id FROM remote_build_journal
WHERE role = 'owner' AND state = 'finished' AND identity_frozen = 1
ORDER BY updated_at, run_id;
