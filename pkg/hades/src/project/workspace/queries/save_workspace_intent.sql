INSERT OR REPLACE INTO workspace_intents (
    flow_id, project_root, scope_json, recorded_root_ref, provider_name, agent_name, cancel_mode, project_id, team_provider, team_leader, owner_kind, owner_ref, controller, review_parent_json, phase_branch
)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15);
