SELECT flow_id, execution_id, discuss_session_id, execution_root, failure_json FROM delegated_sessions WHERE delegation_id = ?1;
