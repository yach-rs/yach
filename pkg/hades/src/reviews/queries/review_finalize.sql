UPDATE reviews
SET result = ?2, finalized_at = ?3
WHERE id = ?1 AND result = 'pending' AND finalized_at IS NULL;
