UPDATE ticket_stages SET status = ?2
WHERE ticket_id = ?1 AND stage_number >= ?3 AND execution_id IS NULL AND status IN ('"upcoming"', '"launchFailed"');
