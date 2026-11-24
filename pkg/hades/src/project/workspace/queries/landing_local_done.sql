UPDATE job_records SET landing_phase = 'local_ref_done'
WHERE execution_id = ?1 AND landing_decision = ?2
  AND landing_phase IN ('decided', 'archived')
  AND landing_marker = 1 AND publication_descriptor_json IS NOT NULL;
