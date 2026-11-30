SELECT destination_override, edited_commit_message FROM ticket_approval_records
WHERE ticket_id = ?1 AND stage_number = ?2;
