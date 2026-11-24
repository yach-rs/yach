SELECT source_domain_id, signed_bytes, event_id, report_reference, source_proof_reference
FROM job_record_verification_reports
WHERE execution_id = ?1 AND record_root = ?2;
