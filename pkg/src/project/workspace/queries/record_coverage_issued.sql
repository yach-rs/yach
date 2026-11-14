UPDATE job_record_coverage SET issued = 1
WHERE execution_id = ?1 AND recipient = ?2
  AND EXISTS (SELECT 1 FROM job_record_recipients
              WHERE execution_id = ?1 AND controller = ?2);
