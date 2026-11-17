SELECT 1 WHERE EXISTS (SELECT 1 FROM gate_decisions WHERE ticket_id=?1 AND stage_number=?2 AND kind='override') OR EXISTS (SELECT 1 FROM gate_openings WHERE ticket_id=?1 AND stage_number=?2);
