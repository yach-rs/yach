UPDATE reviews SET deferred_at = ?2 WHERE id = ?1 AND result = 'pending' AND deferred_at IS NULL;
