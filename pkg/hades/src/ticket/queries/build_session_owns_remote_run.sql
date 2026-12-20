SELECT 1 FROM ticket_build_runs
WHERE run_id = ?1 AND requesting_session_id = ?2 AND dispatch_role = 'owner'
  AND ticket_id IS NULL AND stage_number IS NULL;
