SELECT stage_number, display_name
FROM ticket_stages
WHERE ticket_id = ?1 AND display_name IS NOT NULL;
