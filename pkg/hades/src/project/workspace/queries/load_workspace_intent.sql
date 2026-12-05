SELECT project_root, scope_json, recorded_root_ref, provider_name, agent_name, cancel_mode, project_id, team_provider, team_leader, owner_kind, owner_ref, controller, review_parent_json, phase_branch
FROM workspace_intents
WHERE flow_id = ?1;
