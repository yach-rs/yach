INSERT INTO workshop_bill_evidence (id, room, reason, evidence_json, attribution_json, verdict, failure, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, 'pending', NULL, ?6);
