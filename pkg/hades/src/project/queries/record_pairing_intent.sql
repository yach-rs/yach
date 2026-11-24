INSERT INTO project_pairing_intents (expected_machine_id, intent, adoption_candidate, grant_phase)
VALUES (?1, ?2, 0, 'intent')
ON CONFLICT(expected_machine_id) DO NOTHING
