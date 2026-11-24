SELECT s.session_id, ?3 FROM project_sonya_sessions s JOIN workshop_researchers r ON r.project_id = s.project_id WHERE r.room = ?1 AND s.purpose = ?2;
