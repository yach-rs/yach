INSERT INTO session_tracker (session_id, driver, updated_at)
VALUES (?1, ?2, ?3)
ON CONFLICT(session_id) DO UPDATE SET
    driver = excluded.driver,
    updated_at = excluded.updated_at;
