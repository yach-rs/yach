SELECT id, text FROM workshop_direct_briefs
WHERE target_session_id = ?1 AND delivered = 0 ORDER BY sequence;
