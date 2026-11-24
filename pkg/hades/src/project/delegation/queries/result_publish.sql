UPDATE project_delegations SET result_descriptor_json = ?4
WHERE id = ?1 AND result_commit = ?2 AND result_transfer_id = ?3
  AND (result_descriptor_json IS NULL OR result_descriptor_json = ?4);
