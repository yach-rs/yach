UPDATE publishing_operations
SET status = 'uncertain', finished_at = unixepoch()
WHERE status = 'running';
