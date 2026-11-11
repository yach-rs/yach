UPDATE ticket_stages SET just_do_it = 1
WHERE ticket_id = ?1 AND stage_number = ?2 AND status = '"upcoming"'
