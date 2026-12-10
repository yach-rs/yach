INSERT INTO profile_import_ledger (kind, source_id, local_id)
VALUES (?1, ?2, NULL)
ON CONFLICT (kind, source_id) DO NOTHING;
