INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landed_at, root_id, scope_json, root_kind, root_mount, root_commit)
VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9)
ON CONFLICT(execution_id) DO UPDATE SET
    record_location = excluded.record_location,
    landing_marker = 1,
    landed_at = excluded.landed_at,
    root_id = excluded.root_id,
    scope_json = excluded.scope_json,
    root_kind = excluded.root_kind,
    root_mount = excluded.root_mount,
    root_commit = excluded.root_commit
WHERE job_records.landing_marker = 0 AND job_records.flow_id = excluded.flow_id;
