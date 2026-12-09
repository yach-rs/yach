SELECT stage_number, plan_id, mode, dynamic_schema, affixed, created_at
FROM todo_stage_plans WHERE ticket_id = ?1 ORDER BY stage_number;
