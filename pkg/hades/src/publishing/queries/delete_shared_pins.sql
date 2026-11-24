DELETE FROM publishing_shared_pins WHERE operation_id = ?1 AND pin_name = ?2
AND EXISTS (SELECT 1 FROM publishing_shared_intents
            WHERE operation_id = ?1 AND phase IN ('cancelled_before_submission', 'rejected'));
