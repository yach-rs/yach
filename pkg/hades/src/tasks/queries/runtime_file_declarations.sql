SELECT t.id, t.stage_number, t.created_at, t.updated_at, t.payload, t.kind,
       t.review_schema_snapshot, p.dynamic_schema, p.affixed
FROM todo_todos t
LEFT JOIN todo_stage_plans p ON p.ticket_id = t.ticket_id AND p.stage_number = t.stage_number
WHERE t.ticket_id = ?1 AND NOT t.cancelled AND t.superseded_by IS NULL
ORDER BY t.stage_number, t.created_at, t.id;
