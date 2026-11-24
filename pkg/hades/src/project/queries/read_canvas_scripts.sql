SELECT scripts_json FROM project_canvas_scripts
WHERE owner_key IN (?1, '')
ORDER BY CASE WHEN owner_key = ?1 THEN 0 ELSE 1 END LIMIT 1;
