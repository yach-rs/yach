SELECT descriptor_json, envelope_json FROM job_record_recipients
WHERE execution_id = ?1 AND controller = ?2;
