SELECT 1 FROM todo_dependencies d
JOIN todo_todos a ON a.id = d.todo_id
JOIN todo_todos b ON b.id = d.depends_on
WHERE (a.ticket_id = ?1 AND b.ticket_id != ?1)
   OR (a.ticket_id != ?1 AND b.ticket_id = ?1)
LIMIT 1
