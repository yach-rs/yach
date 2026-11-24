SELECT a.purpose, a.member_key, a.attempt_number, a.status
FROM ticket_review_attempts a
WHERE a.ticket_id = ?1 AND a.stage_number = ?2 AND a.execution_id = ?3
  AND a.attempt_number = (
      SELECT MAX(b.attempt_number) FROM ticket_review_attempts b
      WHERE b.ticket_id = a.ticket_id AND b.stage_number = a.stage_number
        AND b.execution_id = a.execution_id AND b.purpose = a.purpose AND b.member_key = a.member_key
  )
ORDER BY a.purpose, a.member_key;
