UPDATE job_records SET landing_capture_json = ?2,
    captured_project_id = COALESCE(json_extract(?2, '$.Captured.project_id'),
        (SELECT project_id FROM workspace_intents WHERE flow_id = job_records.flow_id)),
    captured_ticket_id = json_extract(?2, '$.Captured.ticket_id'),
    captured_stage_number = json_extract(?2, '$.Captured.stage_number')
WHERE execution_id = ?1 AND landing_capture_json IS NULL;
