-- Freeze record inputs before writing Parquet so interrupted retries cannot recapture changed facts.
ALTER TABLE job_records ADD COLUMN landing_capture_json TEXT;
ALTER TABLE job_records ADD COLUMN landing_record_json TEXT;
