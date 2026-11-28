INSERT INTO review_adopted_tasks (review_id, source_finding_id, source_index, target_finding_id, task_json)
VALUES (?1, ?2, ?3, ?4, ?5)
ON CONFLICT (review_id, source_finding_id, source_index) DO NOTHING;
