SELECT id, review_id, actor_kind, actor_provider, actor_name, actor_session_id, title, expected, actual, impact, risk, evidence, remediation_task, revision_marker, requested_at, finalized_at, fields_json, tasks_json, created_tasks_json,
       (SELECT json_group_array(v.review_id)
        FROM review_verifications v JOIN reviews r ON r.id = v.review_id
        WHERE v.finding_id = findings.id AND r.finalized_at IS NOT NULL)
FROM findings WHERE review_id = ?1 ORDER BY position;
