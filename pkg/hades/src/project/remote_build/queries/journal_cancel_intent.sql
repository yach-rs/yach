UPDATE remote_build_journal SET failure_category = '"cancelled"'
WHERE run_id = ?1 AND role = 'owner' AND identity_frozen = 0;
