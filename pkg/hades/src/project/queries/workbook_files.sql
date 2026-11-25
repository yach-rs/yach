SELECT role, location, owner, path FROM project_workbook_files WHERE workbook_id = ?1 ORDER BY role, position
