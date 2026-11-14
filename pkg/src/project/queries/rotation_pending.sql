SELECT rotation_id, peer, payload_json FROM rotation_outbox
WHERE delivered = 0 ORDER BY rowid;
