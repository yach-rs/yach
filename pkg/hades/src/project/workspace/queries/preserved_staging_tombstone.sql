INSERT INTO preserved_source_purged (ticket_id) VALUES (?1) ON CONFLICT DO NOTHING;
