UPDATE ticket_merge_back SET worktree_path = ?4, managed_parent = ?5, destination = ?6,
    destination_tip = ?7, phase_ref_oid = ?8, destination_pinned = 1
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = 'pending' AND worktree_id IS NOT NULL
  AND (destination_pinned = 0 OR (worktree_path IS ?4 AND managed_parent IS ?5
        AND destination IS ?6));
