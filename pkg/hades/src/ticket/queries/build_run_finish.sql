UPDATE ticket_build_runs SET state = ?2, failure_category = ?3, exit_code = ?4, finished_at = ?5 WHERE run_id = ?1 AND state = 'running' AND ?2 IN ('succeeded', 'failed');
