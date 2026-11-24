SELECT json_extract(payload_json, '$.room') FROM workshop_trials WHERE id = ?1;
