SELECT COALESCE(MAX(position) + 1, 0) FROM project_workbook_files WHERE workbook_id = ?1 AND role = ?2
