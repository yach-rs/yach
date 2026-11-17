SELECT project_id, selection_json, flow_id, execution_id, work_completed FROM gate_instances WHERE ticket_id=?1 AND stage_number=?2;
