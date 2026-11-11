SELECT id, name, is_platform_default, created_at
FROM permission_sets
ORDER BY is_platform_default DESC, id;
