UPDATE job_records SET landing_phase = 'done'
WHERE execution_id = ?1 AND landing_decision = ?2 AND landing_phase = 'local_ref_done'
  AND landing_marker = 1 AND publication_descriptor_json IS NOT NULL AND landing_result_json IS NOT NULL;
