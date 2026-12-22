UPDATE remote_build_journal
SET state = ?4,
    failure_category = CASE WHEN role = 'owner' AND failure_category = '"cancelled"' THEN failure_category WHEN ?6 IS NOT NULL THEN ?6 ELSE failure_category END,
    start_sent_at = CASE WHEN ?4 = 'start_sent' THEN ?5 ELSE start_sent_at END,
    identity_frozen = CASE WHEN ?4 IN ('refused', 'unconfirmed', 'failed_before_start', 'abandoned', 'closed_before_start') THEN 1 ELSE identity_frozen END,
    final_stdout_length = CASE WHEN ?4 IN ('refused', 'unconfirmed', 'failed_before_start', 'abandoned', 'closed_before_start') THEN 0 ELSE final_stdout_length END,
    final_stderr_length = CASE WHEN ?4 IN ('refused', 'unconfirmed', 'failed_before_start', 'abandoned', 'closed_before_start') THEN 0 ELSE final_stderr_length END,
    updated_at = ?5,
    progress_at = ?5
WHERE run_id = ?1 AND role = ?2 AND state = ?3 AND identity_frozen = 0
  AND (
    (role = 'owner' AND (
      (state = 'claimed' AND ?4 = 'staging') OR
      (state = 'staging' AND ?4 = 'prepared') OR
      (state = 'prepared' AND ?4 = 'start_sent') OR
      (state = 'start_sent' AND ?4 = 'executing') OR
      (state = 'executing' AND ?4 = 'finished') OR
      (state IN ('claimed', 'staging', 'prepared') AND ?4 = 'closed_before_start' AND start_sent_at IS NULL) OR
      (state IN ('start_sent', 'executing') AND ?4 = 'uncertain') OR
      (state = 'uncertain' AND ?4 IN ('executing', 'finished'))
    )) OR
    (role = 'executor' AND (
      (state = 'staging' AND ?4 = 'prepared') OR
      (state = 'prepared' AND ?4 = 'start_attempted') OR
      (state = 'start_attempted' AND ?4 IN ('executing', 'failed_before_start')) OR
      (state = 'executing' AND ?4 = 'finished') OR
      (state IN ('staging', 'prepared') AND ?4 IN ('refused', 'unconfirmed', 'abandoned'))
    )) OR
    (role = 'mirror' AND (
      (state = 'claimed' AND ?4 IN ('staging', 'executing', 'uncertain', 'finished', 'closed_before_start')) OR
      (state = 'staging' AND ?4 IN ('executing', 'uncertain', 'finished', 'closed_before_start')) OR
      (state = 'executing' AND ?4 IN ('uncertain', 'finished')) OR
      (state = 'uncertain' AND ?4 IN ('executing', 'finished'))
    ))
  );
