UPDATE remote_build_journal
SET state = ?3, terminal_state = ?4, exit_code = ?5,
    failure_category = CASE WHEN ?10 = 1 AND role = 'owner' AND failure_category = '"cancelled"' THEN failure_category ELSE ?6 END,
    final_stdout_length = ?7, final_stderr_length = ?8,
    identity_frozen = 1, updated_at = ?9, progress_at = ?9
WHERE run_id = ?1 AND role = ?2 AND identity_frozen = 0
  AND (
    (?3 = 'finished' AND (
      (role = 'owner' AND state IN ('executing', 'uncertain', 'finished')) OR
      (role = 'executor' AND state IN ('executing', 'finished')) OR
      (role = 'mirror' AND state IN ('claimed', 'staging', 'executing', 'uncertain', 'finished'))
    )) OR
    (?3 = 'closed_before_start' AND start_sent_at IS NULL AND (
      (role = 'owner' AND state IN ('claimed', 'staging', 'prepared', 'closed_before_start')) OR
      (role = 'mirror' AND state IN ('claimed', 'staging', 'closed_before_start'))
    )) OR
    (role = 'executor' AND ?3 IN ('refused', 'unconfirmed', 'abandoned')
      AND state IN ('staging', 'prepared', ?3)) OR
    (role = 'executor' AND ?3 = 'failed_before_start' AND state IN ('start_attempted', 'failed_before_start'))
  );
