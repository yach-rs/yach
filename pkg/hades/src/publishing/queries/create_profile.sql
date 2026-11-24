INSERT INTO publishing_profiles (id, name, provider, settings, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, unixepoch(), unixepoch()) ON CONFLICT(name) DO NOTHING
