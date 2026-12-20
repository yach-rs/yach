UPDATE ticket_build_runs SET remote_phase = COALESCE(?2, remote_phase), machine_id = COALESCE(?3, machine_id), omissions = COALESCE(?4, omissions) WHERE run_id = ?1 AND state = 'running';
