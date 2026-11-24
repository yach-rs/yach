UPDATE ticket_interactive_sessions SET failure_json = NULL WHERE session_id = ?1 AND failure_json IS NOT NULL
