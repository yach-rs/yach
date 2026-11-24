INSERT INTO publishing_shared_wraps
    (collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
     publication_operation_id, record_root, target_machine_id, certificate_revision,
     envelope_reference, envelope_digest, envelope_bytes)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
WHERE EXISTS (SELECT 1 FROM publishing_shared_intents WHERE operation_id = ?5
              AND phase IN ('persisted', 'wraps_staged'))
ON CONFLICT DO NOTHING;
