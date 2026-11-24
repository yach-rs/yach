INSERT INTO removal_outbox (machine_id, peer) VALUES (?1, ?2) ON CONFLICT(machine_id, peer) DO NOTHING;
