UPDATE remote_build_journal SET handoff_state = ?2, updated_at = ?3, progress_at = ?3
WHERE run_id = ?1 AND role = 'authority' AND (handoff_state = ?2 OR (handoff_state = 'none' AND ?2 = 'written') OR (handoff_state = 'written' AND ?2 = 'delivered'));
