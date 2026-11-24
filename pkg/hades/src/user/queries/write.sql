INSERT INTO user_state (id, state) VALUES (1, ?1)
ON CONFLICT(id) DO UPDATE SET state = excluded.state;
