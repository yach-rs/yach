UPDATE project_delegations SET record_read_revoked = 1 WHERE id = ?1 AND record_read_revoked = 0;
