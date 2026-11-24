UPDATE delegated_sessions SET failure_json = NULL WHERE discuss_session_id = ?1 AND failure_json IS NOT NULL;
