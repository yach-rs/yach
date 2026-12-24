WITH declarations AS (
SELECT t.id, t.stage_number, t.created_at, t.updated_at, t.payload, t.kind,
       t.review_schema_snapshot, p.dynamic_schema, p.affixed, t.progress,
       coalesce(t.review_schema_snapshot, CASE t.kind WHEN 'dynamic' THEN p.dynamic_schema
                ELSE json_extract(p.affixed, '$.schema') END) AS pinned_schema
FROM todo_todos t
LEFT JOIN todo_stage_plans p ON p.ticket_id = t.ticket_id AND p.stage_number = t.stage_number
WHERE t.ticket_id = ?1 AND NOT t.cancelled AND t.superseded_by IS NULL
)
SELECT id, stage_number, created_at, updated_at, payload, kind, review_schema_snapshot, dynamic_schema, affixed,
       (SELECT field_name FROM todo_schema_capture_fields
        WHERE schema_id = json_extract(pinned_schema, '$.schema_id')
          AND revision <= json_extract(pinned_schema, '$.revision')
        ORDER BY revision DESC LIMIT 1),
       progress
FROM declarations ORDER BY stage_number, created_at, id;
