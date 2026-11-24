UPDATE workshop_launch_uses SET session_id = ?2 WHERE id = ?1 AND session_id IS NULL;
