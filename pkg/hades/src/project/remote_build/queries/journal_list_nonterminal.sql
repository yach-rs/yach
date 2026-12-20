SELECT run_id FROM remote_build_journal
WHERE role = ?1 AND (identity_frozen = 0 OR state NOT IN (
    'finished', 'refused', 'unconfirmed', 'failed_before_start', 'abandoned', 'closed_before_start'
))
ORDER BY created_at, run_id;
