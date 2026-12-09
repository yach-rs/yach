SELECT DISTINCT t.id
FROM tickets t
JOIN ticket_archive_index a ON a.ticket_id = t.id
LEFT JOIN ticket_stages s ON s.ticket_id = t.id AND s.child_flow_id = ?2 AND s.execution_id = ?3
LEFT JOIN job_records r ON r.captured_ticket_id = t.id AND r.flow_id = ?2 AND r.execution_id = ?3
WHERE t.project_id = ?1 AND (s.ticket_id IS NOT NULL OR r.captured_ticket_id IS NOT NULL);
