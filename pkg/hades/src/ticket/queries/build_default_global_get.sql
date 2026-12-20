SELECT target_kind, target_machine_id FROM ticket_build_defaults WHERE build_work_item_id = ?1 AND project_id IS NULL;
