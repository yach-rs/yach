SELECT envelope_reference, envelope_digest, envelope_bytes FROM publishing_shared_wraps
WHERE collective_domain_id = ?1 AND origin_owner_user_id = ?2 AND source_project_id = ?3
  AND source_ticket_id = ?4 AND publication_operation_id = ?5 AND record_root = ?6
  AND target_machine_id = ?7 AND certificate_revision = ?8;
