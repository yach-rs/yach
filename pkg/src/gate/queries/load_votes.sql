SELECT vote_id, seq, identity_kind, agent_provider, agent_name, decision FROM gate_votes WHERE ticket_id=?1 AND stage_number=?2 AND execution_id=?3 ORDER BY seq;
