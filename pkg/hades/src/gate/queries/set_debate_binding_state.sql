UPDATE gate_debate_bindings
SET state = ?4, block_reason = CASE WHEN ?4 = 'blocked' THEN ?5 ELSE NULL END, updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND (?4 != 'blocked' OR ?5 IS NOT NULL)
  AND (
    (state = 'reserved' AND ?4 IN ('launch_unknown', 'started', 'blocked', 'closed')) OR
    (state = 'launch_unknown' AND ?4 IN ('started', 'blocked', 'closed')) OR
    (state = 'started' AND ?4 IN ('blocked', 'closed')) OR
    (state = 'bound' AND ?4 IN ('blocked', 'closed')) OR
    (state IN ('terminal', 'blocked') AND ?4 = 'closed')
  );
