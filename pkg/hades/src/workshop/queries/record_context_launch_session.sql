UPDATE workshop_launch_uses SET session_id = ?1
WHERE project_id = ?2 AND execution_id = ?3 AND adoption_id = ?4
  AND launch_type = ?5 AND (session_id IS NULL OR session_id = ?1);
