INSERT INTO gate_sonya_denials (scope, project_id, ticket_id, stage_number, recorded_at)
VALUES (?1, ?2, ?3, ?4, ?5)
ON CONFLICT (scope, project_id, ticket_id, stage_number) DO NOTHING;
