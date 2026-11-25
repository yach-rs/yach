SELECT execution_id, landed_at FROM job_records WHERE flow_id = ?1 ORDER BY landed_at DESC, execution_id DESC LIMIT 1;
