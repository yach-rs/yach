UPDATE workspace_intents SET project_root = ?2 WHERE flow_id = ?1 AND project_root IS NOT NULL AND project_root <> ?2;
