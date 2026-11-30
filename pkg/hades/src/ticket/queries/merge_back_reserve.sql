INSERT INTO ticket_merge_back (ticket_id, stage_number, attempt_id, worktree_id, state)
VALUES (?1, ?2, ?3, ?4, 'pending')
ON CONFLICT (ticket_id, stage_number) DO UPDATE SET
    attempt_id = excluded.attempt_id, flow_id = NULL, execution_id = NULL,
    destination = CASE WHEN destination_pinned = 0 THEN NULL ELSE destination END,
    destination_tip = CASE WHEN destination_pinned = 0 THEN NULL ELSE destination_tip END,
    phase_ref_oid = CASE WHEN destination_pinned = 0 THEN NULL ELSE phase_ref_oid END,
    state = 'pending', terminal_evidence = NULL, refusal_reason = NULL,
    returned_commit = NULL, returned_attempt_id = NULL, session_resolved_attempt_id = NULL,
     session_resolved_commit = NULL, session_id = NULL, automated_session_id = NULL,
     session_failed = 0, cleanup_status = 'not-started'
WHERE ticket_merge_back.attempt_id = ?5 AND ticket_merge_back.state = 'failed-preserved';
