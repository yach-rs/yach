SELECT execution_root FROM ticket_interactive_sessions WHERE session_id = ?1
UNION ALL
SELECT worktree_path FROM ticket_merge_back
WHERE worktree_path IS NOT NULL AND (session_id = ?1 OR automated_session_id = ?1)
