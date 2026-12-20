SELECT run_id FROM ticket_build_runs AS run
WHERE run.state = 'running'
  AND run.dispatch_role IS NOT NULL
  AND run.started_at < ?1
  AND NOT EXISTS (SELECT 1 FROM remote_build_journal AS journal WHERE journal.run_id = run.run_id)
ORDER BY run.started_at, run.run_id;
