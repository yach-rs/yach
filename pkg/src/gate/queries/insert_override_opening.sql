INSERT OR IGNORE INTO gate_openings (ticket_id, stage_number, basis, opened_at, evidence_json)
VALUES (?1, ?2, 'override', ?3, ?4);
