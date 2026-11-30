SELECT p.has_gallery
FROM ticket_bundle_pins p JOIN tickets t ON t.id = p.ticket_id
WHERE p.ticket_id = ?1 AND p.pin_state = 'pinned' AND t.state = '"active"'
  AND t.current_stage = ?2 AND NOT EXISTS (SELECT 1 FROM ticket_archives a WHERE a.ticket_id = t.id);
