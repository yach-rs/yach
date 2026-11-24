SELECT execution_id, record_location, publication_descriptor_json, landing_result_json, flow_id
FROM job_records
WHERE landing_decision = 'discarded' AND landing_phase = 'done' AND landing_marker = 1
  AND discard_retention_deadline IS NOT NULL AND discard_retention_deadline <= ?1
  AND (publication_descriptor_json IS NOT NULL OR record_location <> '');
