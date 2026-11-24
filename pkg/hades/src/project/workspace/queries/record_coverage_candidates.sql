SELECT DISTINCT j.execution_id, j.captured_project_id
FROM job_records j JOIN project_delegations d
  ON json_extract(d.execution_id, '$') = j.execution_id
WHERE j.landing_marker = 1 AND j.landing_phase = 'done'
  AND j.captured_project_id IS NOT NULL
  AND d.record_read_revoked = 0 AND d.phase IN ('running', 'finished', 'landed')
  AND json_extract(d.manifest, '$.project_id') = j.captured_project_id
  AND json_extract(d.manifest, '$.controller') = json_extract(?1, '$')
ORDER BY j.execution_id;
