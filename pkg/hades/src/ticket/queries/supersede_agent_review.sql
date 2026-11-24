UPDATE ticket_review_attempts SET status = 'superseded', updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND purpose = 'agent_review' AND member_key = ?4 AND attempt_number = ?5
  AND status IN ('failed', 'completed_without_vote')
  AND attempt_number = (SELECT MAX(attempt_number) FROM ticket_review_attempts
      WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
        AND purpose = 'agent_review' AND member_key = ?4)
  AND EXISTS (SELECT 1 FROM gate_instances WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3)
  AND NOT EXISTS (SELECT 1 FROM gate_openings WHERE ticket_id = ?1 AND stage_number = ?2);
