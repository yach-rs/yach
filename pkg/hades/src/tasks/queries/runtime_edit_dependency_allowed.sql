WITH RECURSIVE ancestors(id) AS (
    SELECT ?1 UNION SELECT d.depends_on FROM todo_dependencies d JOIN ancestors a ON d.todo_id = a.id
)
SELECT 1 FROM todo_todos WHERE id = ?1 AND ticket_id = ?2 AND stage_number = ?3
AND NOT EXISTS (SELECT 1 FROM ancestors WHERE id = ?4);
