SELECT manifest, phase, execution_id, record_read_revoked, result_commit, result_transfer_id, result_descriptor_json, result_terminal_evidence_json FROM project_delegations WHERE id = ?1;
