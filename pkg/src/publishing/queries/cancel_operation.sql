UPDATE publishing_operations
SET status = CASE WHEN EXISTS (
    SELECT 1 FROM publishing_shared_intents
    WHERE operation_id = ?1 AND phase IN ('submission_started', 'pending_uncertain', 'committed', 'rejected')
) THEN 'uncertain' ELSE 'cancelled' END
WHERE id = ?1 AND status = 'running';
