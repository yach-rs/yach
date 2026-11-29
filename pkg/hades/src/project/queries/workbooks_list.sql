SELECT id, level, project_id, name, description, updated_at FROM project_workbooks
WHERE (?1 IS NULL OR level = ?1) AND (?2 IS NULL OR project_id = ?2)
ORDER BY level, name COLLATE NOCASE, id
