DELETE FROM session_join_outcomes WHERE session_id IN (
    SELECT session_id FROM ticket_interactive_sessions WHERE ticket_id = ?1
    UNION SELECT session_id FROM ticket_merge_back WHERE ticket_id = ?1 AND session_id IS NOT NULL
    UNION SELECT automated_session_id FROM ticket_merge_back WHERE ticket_id = ?1 AND automated_session_id IS NOT NULL
    UNION SELECT session_id FROM ticket_interrupted_runs WHERE ticket_id = ?1 AND session_id IS NOT NULL
    UNION SELECT session_id FROM sonya_scope_sessions WHERE ticket_id = ?1 AND scope_kind = 'ticket'
    UNION SELECT d.discuss_session_id FROM delegated_sessions d JOIN ticket_stages s ON s.delegation_id = d.delegation_id WHERE s.ticket_id = ?1
) AND NOT EXISTS (SELECT 1 FROM ticket_archive_sessions other WHERE other.ticket_id <> ?1 AND other.session_id = session_join_outcomes.session_id)
  AND NOT EXISTS (SELECT 1 FROM ticket_interactive_sessions other WHERE other.ticket_id <> ?1 AND other.session_id = session_join_outcomes.session_id)
  AND NOT EXISTS (SELECT 1 FROM sonya_scope_sessions other WHERE (other.ticket_id IS NULL OR other.ticket_id <> ?1) AND other.session_id = session_join_outcomes.session_id)
  AND NOT EXISTS (SELECT 1 FROM gate_votes other WHERE other.ticket_id <> ?1 AND other.discuss_session_id = session_join_outcomes.session_id)
  AND NOT EXISTS (SELECT 1 FROM ticket_interrupted_runs other WHERE other.ticket_id <> ?1 AND other.session_id = session_join_outcomes.session_id)
  AND NOT EXISTS (SELECT 1 FROM ticket_merge_back other WHERE other.ticket_id <> ?1 AND (other.session_id = session_join_outcomes.session_id OR other.automated_session_id = session_join_outcomes.session_id))
  AND NOT EXISTS (SELECT 1 FROM delegated_sessions d JOIN ticket_stages other ON other.delegation_id = d.delegation_id WHERE other.ticket_id <> ?1 AND d.discuss_session_id = session_join_outcomes.session_id);
DELETE FROM delegated_sessions WHERE delegation_id IN (SELECT delegation_id FROM ticket_stages WHERE ticket_id = ?1 AND delegation_id IS NOT NULL)
    AND NOT EXISTS (SELECT 1 FROM ticket_stages other WHERE other.ticket_id <> ?1 AND other.delegation_id = delegated_sessions.delegation_id);
DELETE FROM sonya_scope_sessions WHERE scope_kind = 'ticket' AND ticket_id = ?1;
DELETE FROM ticket_reconciliation_briefs WHERE ticket_id = ?1;
DELETE FROM ticket_interrupted_runs WHERE ticket_id = ?1;
DELETE FROM ticket_merge_back WHERE ticket_id = ?1;
DELETE FROM ticket_stage_launches WHERE ticket_id = ?1;
DELETE FROM ticket_interactive_sessions WHERE ticket_id = ?1;
DELETE FROM ticket_landing_dispositions WHERE ticket_id = ?1;
DELETE FROM ticket_reopen_sources WHERE ticket_id = ?1;
