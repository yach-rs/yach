INSERT INTO todo_todos (id, ticket_id, stage_number, kind, title, payload, progress, created_at, updated_at)
SELECT ?1, ?2, ?3, 'dynamic', ?4, ?5, 'pending', ?6, ?6
WHERE EXISTS (
 SELECT 1 FROM tickets t JOIN todo_stage_plans p ON p.ticket_id = t.id
 JOIN ticket_stages s ON s.ticket_id = p.ticket_id AND s.stage_number = p.stage_number
 WHERE t.id = ?2 AND t.state = '"active"'
 AND NOT EXISTS (SELECT 1 FROM ticket_archives a WHERE a.ticket_id = t.id)
 AND p.stage_number = ?3 AND p.plan_id = ?7 AND p.mode IN ('dynamic', 'hybrid')
);
