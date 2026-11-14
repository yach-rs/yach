INSERT INTO rotation_outbox (rotation_id, peer, payload_json)
VALUES (?1, ?2, ?3)
ON CONFLICT (rotation_id, peer) DO UPDATE SET payload_json = excluded.payload_json
WHERE rotation_outbox.payload_json = excluded.payload_json;
