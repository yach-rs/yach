ALTER TABLE ticket_build_runs ADD COLUMN requesting_session_id TEXT;
CREATE INDEX ticket_build_runs_running ON ticket_build_runs(state) WHERE state = 'running';
