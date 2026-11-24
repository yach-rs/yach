SELECT plan_id, mode, dynamic_schema, affixed, created_at FROM todo_stage_plans WHERE ticket_id = ?1 AND stage_number = ?2;
