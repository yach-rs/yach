SELECT run_id, stage_number, build_name, state, exit_code, started_at, finished_at
FROM ticket_build_runs WHERE ticket_id = ?1 AND state != 'running' AND finished_at IS NOT NULL
ORDER BY started_at, run_id;
