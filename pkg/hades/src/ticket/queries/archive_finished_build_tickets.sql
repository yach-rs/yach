SELECT DISTINCT ticket_id FROM ticket_build_runs WHERE ticket_id IS NOT NULL AND finished_at IS NOT NULL;
