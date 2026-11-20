UPDATE workshop_trials SET observed_json = json_set(observed_json, '$.acknowledged', json('true')),
    updated_at = unixepoch() WHERE id = ?1 AND delegation_id = ?2 AND observed_json IS NOT NULL;
