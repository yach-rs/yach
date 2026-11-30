WITH last_use AS (
    SELECT json_extract(schema_snapshot_json, '$.id') AS schema_id, MAX(requested_at) AS used_at
    FROM reviews
    WHERE schema_snapshot_json IS NOT NULL AND json_valid(schema_snapshot_json)
    GROUP BY schema_id
)
SELECT s.id, s.name, s.revision, s.fields_json, s.task_schema_id, s.allow_parent, s.updated_at, u.used_at,
    s.finalization_message_json
FROM review_schemas AS s LEFT JOIN last_use AS u ON u.schema_id = s.id
ORDER BY s.name, s.id;
