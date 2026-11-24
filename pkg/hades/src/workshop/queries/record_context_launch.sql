INSERT INTO workshop_launch_uses
    (id, adoption_id, work_item_id, revision, project_id, target_json, launch_type, execution_id, owner_evidence_json, anchor_key, recorded_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?10, ?7, ?8, ?9, unixepoch())
ON CONFLICT(anchor_key) DO UPDATE SET anchor_key = excluded.anchor_key
WHERE adoption_id = excluded.adoption_id AND work_item_id = excluded.work_item_id
  AND revision = excluded.revision AND project_id = excluded.project_id
  AND target_json = excluded.target_json AND execution_id = excluded.execution_id
  AND owner_evidence_json = excluded.owner_evidence_json;
