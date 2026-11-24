SELECT execution_id, record_root, source_domain_id, signed_bytes, event_id,
       report_reference, source_proof_reference
FROM job_record_verification_reports
WHERE signed_bytes IS NOT NULL AND event_id IS NOT NULL;
