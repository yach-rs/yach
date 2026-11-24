UPDATE saved_responses
SET name = ?2, message = ?3, updated_at = ?4, description = ?5
WHERE id = ?1;
