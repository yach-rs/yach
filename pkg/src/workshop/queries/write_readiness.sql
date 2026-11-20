UPDATE workshop_intents SET state = ?2, updated_at = ?3, readiness_json = ?5 WHERE id = ?1 AND state = ?4;
