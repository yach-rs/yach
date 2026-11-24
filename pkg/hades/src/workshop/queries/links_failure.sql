UPDATE workshop_links SET pending_reason = ?3, updated_at = ?4 WHERE id = ?1 AND pending_revision = ?2;
