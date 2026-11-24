UPDATE ticket_stages SET launch_failure = ?3,
    status = CASE WHEN ?3 IN ('"startRejected"', '"setupFailed"') THEN '"launchFailed"' ELSE status END
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id IS NULL
  AND NOT (?3 = '"invalidStage"' AND coalesce(launch_failure, '') IN ('"setupFailed"', '"setupNotApproved"'));
