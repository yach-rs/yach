SELECT t.id, t.kind, t.title, t.payload, CASE WHEN t.cancelled THEN 'cancelled' ELSE t.progress END, t.created_at, t.updated_at, t.ticket_id, t.stage_number, k.project_id,
       (SELECT json_extract(s.definition, '$.stage.stage.globalWorkbooks') FROM ticket_stages s
         WHERE s.ticket_id = t.ticket_id AND s.stage_number = t.stage_number), t.review_schema_snapshot, t.superseded_by
FROM todo_todos t JOIN tickets k ON k.id = t.ticket_id WHERE t.id = ?1;
