SELECT project_root, scope_json, recorded_root_ref, provider_name, agent_name, cancel_mode
FROM workspace_intents
WHERE flow_id = ?1;
