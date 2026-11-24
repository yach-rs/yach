INSERT INTO session_join_outcomes (
    session_id, acp_session_id, session_directory, joined, outcome_recorded_at
) VALUES (?1, ?2, ?3, ?4, ?5)
ON CONFLICT(session_id) DO UPDATE SET
    acp_session_id = excluded.acp_session_id,
    session_directory = excluded.session_directory,
    joined = excluded.joined,
    outcome_recorded_at = excluded.outcome_recorded_at;
