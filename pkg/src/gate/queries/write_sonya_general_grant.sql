INSERT INTO gate_sonya_general_authority (id, granted, updated_at)
VALUES (1, ?1, ?2)
ON CONFLICT (id) DO UPDATE SET granted = excluded.granted, updated_at = excluded.updated_at;
