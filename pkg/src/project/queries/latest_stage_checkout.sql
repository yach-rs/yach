SELECT json_extract(landing_record_json, '$.capture.Captured.stage_ref')
FROM job_records
WHERE captured_project_id = ?1 AND captured_stage_number IS NOT NULL
  AND landing_marker = 1 AND landing_decision = 'accepted' AND landing_phase = 'done'
ORDER BY landed_at DESC, execution_id DESC LIMIT 1;
