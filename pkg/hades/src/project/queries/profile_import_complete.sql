UPDATE profile_import_ledger SET local_id = ?3
WHERE kind = ?1 AND source_id = ?2 AND local_id IS NULL;
