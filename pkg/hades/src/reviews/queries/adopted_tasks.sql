SELECT source_finding_id, source_index, target_finding_id, task_json
FROM review_adopted_tasks WHERE review_id = ?1 ORDER BY source_finding_id, source_index;
