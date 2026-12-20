SELECT build_work_item_id, project_id, target_kind, target_machine_id FROM ticket_build_defaults WHERE project_id IS NULL OR project_id = ?1 ORDER BY build_work_item_id;
