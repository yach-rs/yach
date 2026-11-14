ALTER TABLE job_records ADD COLUMN captured_project_id TEXT;
ALTER TABLE job_records ADD COLUMN captured_ticket_id TEXT;
ALTER TABLE job_records ADD COLUMN captured_stage_number INTEGER;
CREATE INDEX job_records_captured_project ON job_records(captured_project_id, execution_id);
