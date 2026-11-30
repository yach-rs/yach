INSERT INTO ticket_approval_records (ticket_id, stage_number, destination_override, edited_commit_message)
VALUES (?1, ?2, ?3, ?4)
ON CONFLICT (ticket_id, stage_number) DO UPDATE SET
    destination_override = excluded.destination_override, edited_commit_message = excluded.edited_commit_message;
