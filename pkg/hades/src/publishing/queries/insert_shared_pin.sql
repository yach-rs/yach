INSERT INTO publishing_shared_pins (pin_name, operation_id, record_root)
SELECT ?1, ?2, ?3 WHERE EXISTS (
    SELECT 1 FROM publishing_shared_intents WHERE operation_id = ?2
    AND phase IN ('frozen', 'persisted', 'wraps_staged')
) ON CONFLICT DO NOTHING;
