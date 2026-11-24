SELECT credential_id, project_id, granted_at FROM publishing_credential_projects
WHERE (?1 IS NULL OR credential_id = ?1) AND (?2 IS NULL OR project_id = ?2)
ORDER BY credential_id, project_id
