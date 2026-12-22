SELECT r.run_id, r.stage_number, r.workspace_identity, t.project_id, r.log_destination
FROM ticket_build_runs r JOIN tickets t ON t.id = r.ticket_id
WHERE r.ticket_id = ?1 AND r.finished_at IS NOT NULL;
