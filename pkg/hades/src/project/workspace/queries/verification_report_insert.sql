INSERT INTO job_record_verification_reports (
    execution_id, record_root, source_domain_id, signed_bytes, event_id,
    report_reference, source_proof_reference
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
ON CONFLICT (execution_id, record_root) DO NOTHING;
