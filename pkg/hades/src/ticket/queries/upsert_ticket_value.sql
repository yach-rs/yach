INSERT INTO ticket_values (ticket_id, name, value) VALUES (?1, ?2, ?3)
ON CONFLICT (ticket_id, name) DO UPDATE SET value = excluded.value;
