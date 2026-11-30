SELECT attempt_id, flow_id, execution_id, worktree_id, worktree_path, destination,
       destination_pinned, phase_ref_oid, state, terminal_evidence, refusal_reason,
       returned_commit, returned_attempt_id, cleanup_status, managed_parent, destination_tip,
        session_resolved_attempt_id, session_resolved_commit, session_id, session_failed, automated_session_id
FROM ticket_merge_back WHERE ticket_id = ?1 AND stage_number = ?2;
