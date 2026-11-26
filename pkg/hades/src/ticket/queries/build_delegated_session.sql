SELECT delegation_id, execution_id FROM delegated_sessions WHERE discuss_session_id = ?1 LIMIT 2;
