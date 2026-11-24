CREATE TABLE workshop_stage_drafts (
    id TEXT PRIMARY KEY,
    request TEXT NOT NULL,
    shapes_json TEXT NOT NULL,
    ready INTEGER NOT NULL,
    work_item_id TEXT REFERENCES workshop_work_items(id),
    attribution_json TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

UPDATE workshop_work_revisions
SET payload_json = json_object(
    'room', 'stages',
    'payloadVersion', 1,
    'name', coalesce(json_extract(payload_json, '$.name'), 'stage'),
    'stages', json_array(json_object(
        'name', json_extract(payload_json, '$.name'),
        'child', json(json_extract(payload_json, '$.child')),
        'gate', json(json_extract(payload_json, '$.gate')),
        'permissionSetIds', json(json_extract(payload_json, '$.permissionSetIds'))
    ))
)
WHERE json_extract(payload_json, '$.room') = 'stages' AND json_extract(payload_json, '$.child') IS NOT NULL;

UPDATE workshop_trials
SET payload_json = json_object(
    'room', 'stages',
    'payloadVersion', 1,
    'name', coalesce(json_extract(payload_json, '$.name'), 'stage'),
    'stages', json_array(json_object(
        'name', json_extract(payload_json, '$.name'),
        'child', json(json_extract(payload_json, '$.child')),
        'gate', json(json_extract(payload_json, '$.gate')),
        'permissionSetIds', json(json_extract(payload_json, '$.permissionSetIds'))
    ))
)
WHERE json_extract(payload_json, '$.room') = 'stages' AND json_extract(payload_json, '$.child') IS NOT NULL;

UPDATE workshop_suggestions
SET payload_json = json_object(
    'room', 'stages',
    'payloadVersion', 1,
    'name', coalesce(json_extract(payload_json, '$.name'), 'stage'),
    'stages', json_array(json_object(
        'name', json_extract(payload_json, '$.name'),
        'child', json(json_extract(payload_json, '$.child')),
        'gate', json(json_extract(payload_json, '$.gate')),
        'permissionSetIds', json(json_extract(payload_json, '$.permissionSetIds'))
    ))
)
WHERE payload_json IS NOT NULL
    AND json_extract(payload_json, '$.room') = 'stages'
    AND json_extract(payload_json, '$.child') IS NOT NULL;
