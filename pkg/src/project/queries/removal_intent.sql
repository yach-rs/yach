INSERT INTO machine_removals (machine_id, body_json, state) VALUES (?1, ?2, 'intent') ON CONFLICT(machine_id) DO NOTHING;
