SELECT id, payload_json, flow_id, delegation_id, status, observed_json FROM workshop_trials
WHERE delegation_id IS NOT NULL AND (status IN ('running', 'uncertain') OR
    (observed_json IS NOT NULL AND COALESCE(json_extract(observed_json, '$.acknowledged'), 0) = 0));
