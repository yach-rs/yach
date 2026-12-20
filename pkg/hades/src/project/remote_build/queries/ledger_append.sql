INSERT INTO remote_build_ledger (run_id, role, seq, fact, detail, at)
SELECT ?1, ?2, COALESCE(MAX(seq), 0) + 1, ?3, ?4, ?5
FROM remote_build_ledger WHERE run_id = ?1 AND role = ?2
HAVING EXISTS (SELECT 1 FROM remote_build_journal WHERE run_id = ?1 AND role = ?2 AND role = 'executor');
