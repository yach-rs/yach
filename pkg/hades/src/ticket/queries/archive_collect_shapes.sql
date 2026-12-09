SELECT revision, shape_path FROM ticket_shape_history
WHERE ticket_id = ?1 ORDER BY revision;
