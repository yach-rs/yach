SELECT run_id, workspace_identity FROM ticket_build_runs
WHERE ticket_id = ?1 AND finished_at IS NOT NULL;
DELETE FROM ticket_build_runs WHERE ticket_id = ?1 AND finished_at IS NOT NULL;
