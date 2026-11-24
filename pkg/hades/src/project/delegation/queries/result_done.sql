UPDATE project_delegations SET result_effect = 'done'
WHERE id = ?1 AND result_effect = 'pending' AND result_commit = ?2
  AND result_transfer_id = ?3 AND result_descriptor_json = ?4 AND result_ref = ?5;
