INSERT INTO delegated_sessions (delegation_id, flow_id, execution_id, discuss_session_id, execution_root)
VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(delegation_id) DO NOTHING;
