INSERT INTO project_canvas_scripts (owner_key, scripts_json) VALUES (?1, ?2)
ON CONFLICT(owner_key) DO UPDATE SET scripts_json = excluded.scripts_json;
