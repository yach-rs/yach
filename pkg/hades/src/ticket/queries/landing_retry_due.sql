SELECT 1 FROM ticket_landing_dispositions d
WHERE d.execution_id = ?1 AND d.landing_effect = 'pending'
  AND NOT EXISTS (SELECT 1 FROM ticket_stages s WHERE s.execution_id = ?1 AND s.launch_failure = ?2);
