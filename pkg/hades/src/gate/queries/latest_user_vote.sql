SELECT vote_id, decision FROM gate_votes WHERE ticket_id=?1 AND stage_number=?2 AND execution_id=?3 AND identity_kind='user' ORDER BY seq DESC LIMIT 1;
