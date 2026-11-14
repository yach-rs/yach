INSERT INTO job_record_coverage (execution_id, recipient)
VALUES (?1, ?2) ON CONFLICT (execution_id, recipient) DO NOTHING;
