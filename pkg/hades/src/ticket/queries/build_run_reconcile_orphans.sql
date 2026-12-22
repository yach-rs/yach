UPDATE ticket_build_runs SET state = 'failed', failure_category = 'interrupted_at_restart', finished_at = ?1 WHERE state = 'running' AND dispatch_role IS NULL;
