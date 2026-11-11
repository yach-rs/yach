SELECT acp_session_id, session_directory, joined, outcome_recorded_at
FROM session_join_outcomes
WHERE session_id = ?1;
