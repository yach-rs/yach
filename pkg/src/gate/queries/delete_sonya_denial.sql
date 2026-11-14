DELETE FROM gate_sonya_denials
WHERE scope = ?1 AND project_id = ?2 AND ticket_id = ?3 AND stage_number = ?4;
