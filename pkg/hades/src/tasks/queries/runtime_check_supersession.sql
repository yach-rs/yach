WITH RECURSIVE replacements(id, next) AS (
    SELECT replacement.id, replacement.superseded_by
    FROM todo_todos original JOIN todo_todos replacement ON replacement.ticket_id = original.ticket_id
    WHERE original.id = ?1 AND replacement.id = ?2
    UNION
    SELECT task.id, task.superseded_by FROM todo_todos task JOIN replacements r ON task.id = r.next
)
SELECT EXISTS(SELECT 1 FROM replacements) AND NOT EXISTS(SELECT 1 FROM replacements WHERE id = ?1);
