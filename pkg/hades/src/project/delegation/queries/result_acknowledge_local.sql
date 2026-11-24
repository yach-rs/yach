UPDATE project_delegations SET result_acknowledged = 1
WHERE id = ?1 AND result_effect = 'done' AND result_commit = ?2 AND result_transfer_id = ?3 AND result_descriptor_json = ?4;
