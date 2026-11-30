SELECT 1 FROM ticket_merge_back WHERE ticket_id = ?1 AND state != 'returned' LIMIT 1;
