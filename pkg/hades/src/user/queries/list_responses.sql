SELECT id, name, message, source_session_id, source_session_title, created_at, updated_at, description
FROM saved_responses
ORDER BY updated_at DESC, id;
