SELECT id, project_id, patch_json, room, rationale, intent_id, attribution_json, status, reason, created_at
FROM workshop_project_patches
WHERE (?1 IS NULL OR project_id = ?1) AND (?2 IS NULL OR status = ?2)
ORDER BY created_at, id;
