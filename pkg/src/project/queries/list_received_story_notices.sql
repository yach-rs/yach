SELECT b.project_id, s.descriptor, s.last_committed_height
FROM project_received_stories s
JOIN project_collective_bindings b ON b.collective_domain_id = s.collective_domain_id
WHERE b.enabled_state = 'enabled' AND s.listed = 1 AND s.seen = 0;
