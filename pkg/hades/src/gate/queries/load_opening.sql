SELECT o.basis, o.opened_at, o.evidence_json, i.execution_id
FROM gate_openings o LEFT JOIN gate_instances i ON i.ticket_id = o.ticket_id AND i.stage_number = o.stage_number
WHERE o.ticket_id = ?1 AND o.stage_number = ?2;
