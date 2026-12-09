SELECT v.name, p.schema_json, v.value FROM ticket_values v
JOIN tickets t ON t.id = v.ticket_id
LEFT JOIN project_slot_definitions p ON p.project_id = t.project_id AND p.name = v.name
WHERE v.ticket_id = ?1 ORDER BY v.name;
