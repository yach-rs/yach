UPDATE reviews SET finalized_at = ?2 WHERE id = ?1 AND deferred_at IS NOT NULL AND finalized_at IS NULL;
