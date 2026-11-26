SELECT sequence, kind, actor_kind, actor_provider, actor_name, actor_session_id, reason, decided_at FROM decisions WHERE finding_id = ?1 ORDER BY sequence
