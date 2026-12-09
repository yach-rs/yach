SELECT c.ticket_id, t.project_id, c.domain, c.descriptor
FROM ticket_archive_changes c
JOIN tickets t ON t.id = c.ticket_id
JOIN project_collective_bindings b ON b.project_id = t.project_id
WHERE c.change_id = ?1 AND c.kind = 'collaborator'
  AND b.enabled_state = 'enabled' AND b.collective_domain_id = c.domain;
