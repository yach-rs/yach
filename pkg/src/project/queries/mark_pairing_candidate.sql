UPDATE project_pairing_intents SET adoption_candidate = 1, grant_phase = 'candidate'
WHERE expected_machine_id = ?1 AND intent = 'same_user' AND grant_phase != 'complete'
