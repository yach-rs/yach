SELECT id, project_id, title, state, current_stage, work_instruction, closed_at, tags_json, creation_key,
       COALESCE((SELECT just_do_it FROM ticket_stages WHERE ticket_id = tickets.id AND stage_number = 1), 0)
FROM tickets WHERE id = ?1
