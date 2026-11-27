-- Builds no longer carry a scope: a build owned by one project becomes an ordinary link to that project
-- at its current revision, so the project keeps the build and its phase approvals.
INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, applied_at, target_json, created_at, updated_at)
SELECT w.id,
    w.id,
    json_extract(r.payload_json, '$.scope.project'),
    'linked',
    w.current_revision,
    unixepoch(),
    json_object('room', 'build', 'revision', w.current_revision),
    unixepoch(),
    unixepoch()
FROM workshop_work_items w
JOIN workshop_work_revisions r ON r.work_item_id = w.id AND r.revision = w.current_revision
WHERE w.room = 'build'
    AND json_extract(r.payload_json, '$.scope.project') IS NOT NULL
    AND NOT EXISTS (
        SELECT 1 FROM workshop_links l
        WHERE l.work_item_id = w.id
            AND l.project_id = json_extract(r.payload_json, '$.scope.project')
            AND l.detached = 0
    );
