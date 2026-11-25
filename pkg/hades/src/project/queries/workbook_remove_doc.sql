DELETE FROM project_workbook_files
WHERE workbook_id = ?1 AND role = 'doc' AND location = 'vault' AND owner = ?2 AND path = ?3
