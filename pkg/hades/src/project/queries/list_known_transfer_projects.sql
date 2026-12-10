SELECT p.id, p.name, (SELECT COUNT(*) FROM tickets t WHERE t.project_id = p.id)
FROM projects p
WHERE p.machine_kind = 'user_repository'
ORDER BY p.id
LIMIT 2001;
