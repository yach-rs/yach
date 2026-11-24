SELECT payload_json FROM rotation_outbox WHERE rotation_id = ?1 LIMIT 1;
