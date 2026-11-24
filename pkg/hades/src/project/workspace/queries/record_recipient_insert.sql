INSERT INTO job_record_recipients (execution_id, controller, descriptor_json, envelope_json)
SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (
    SELECT 1 FROM job_records WHERE execution_id = ?1 AND publication_descriptor_json = ?3
    AND landing_marker = 1 AND landing_phase = 'done'
    AND (discard_retention_deadline IS NULL OR discard_retention_deadline > unixepoch())
)
AND EXISTS (
    SELECT 1 FROM project_delegations
    WHERE execution_id = ?5 AND record_read_revoked = 0
      AND phase IN ('running', 'finished', 'landed')
      AND json_extract(manifest, '$.project_id') = ?6
      AND json_extract(manifest, '$.controller') = json_extract(?7, '$')
      AND json_extract(manifest, '$.executor') = json_extract(?8, '$')
)
AND NOT EXISTS (SELECT 1 FROM removed_machines WHERE issuer IN (?9, ?10))
ON CONFLICT (execution_id, controller) DO UPDATE SET envelope_json = job_record_recipients.envelope_json;
