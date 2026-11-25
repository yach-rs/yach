SELECT COUNT(*) FROM todo_todos t JOIN tickets k ON k.id = t.ticket_id
WHERE k.state = '"active"' AND instr(t.payload, ?1) > 0;
