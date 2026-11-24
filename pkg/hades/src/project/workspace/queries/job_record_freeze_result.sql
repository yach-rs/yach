UPDATE job_records SET landing_result_json = ?4
WHERE execution_id = ?1 AND flow_id = ?2 AND landing_decision = ?3
  AND landing_marker = 1 AND landing_phase IN ('decided', 'archived', 'local_ref_done')
  AND landing_result_json IS NULL
  AND record_location = ?5 AND landing_record_json = ?6;
