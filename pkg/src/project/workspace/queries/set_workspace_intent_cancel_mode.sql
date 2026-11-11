UPDATE workspace_intents
SET cancel_mode = ?1
WHERE flow_id = ?2;
