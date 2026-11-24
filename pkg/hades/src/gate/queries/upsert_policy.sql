INSERT INTO gate_quorum_policies (id, scope_kind, project_id, mode, revision, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
ON CONFLICT(id) DO UPDATE SET mode = excluded.mode, revision = revision + 1, updated_at = excluded.updated_at;
