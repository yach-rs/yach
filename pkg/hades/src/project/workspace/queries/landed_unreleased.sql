SELECT roots.record_json
FROM workspace_roots AS roots
JOIN job_records AS records ON records.execution_id = roots.execution_id
WHERE records.landing_phase = 'done' AND records.landing_marker = 1
  AND (?1 IS NULL OR roots.execution_id = ?1);
