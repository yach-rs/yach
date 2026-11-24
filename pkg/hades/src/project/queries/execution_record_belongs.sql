SELECT 1 FROM job_records r
LEFT JOIN workspace_intents i ON i.flow_id = r.flow_id
WHERE (r.captured_project_id = ?1 OR (r.captured_project_id IS NULL AND i.project_id = ?1))
  AND r.flow_id = ?2 AND r.execution_id = ?3;
