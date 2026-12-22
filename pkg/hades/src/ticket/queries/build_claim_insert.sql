INSERT INTO ticket_build_runs (run_id, ticket_id, stage_number, machine_id, workspace_identity, build_work_item_id, build_name, state, started_at, requesting_session_id, claim_machine_id, source_machine_id, dispatch_role, remote_phase, log_destination, output_complete, omissions, answers)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
ON CONFLICT DO NOTHING;
