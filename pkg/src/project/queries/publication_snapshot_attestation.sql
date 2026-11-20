SELECT report_reference, source_proof_reference, signed_bytes
FROM job_record_verification_reports
WHERE execution_id = ?1 AND record_root = ?2;
