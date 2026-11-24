SELECT i.ticket_id, i.stage_number FROM gate_instances i
JOIN tickets t ON t.id = i.ticket_id AND t.state = '"active"' AND t.current_stage = i.stage_number
JOIN ticket_stages s ON s.ticket_id = i.ticket_id AND s.stage_number = i.stage_number
    AND s.status = '"running"' AND s.execution_id = i.execution_id AND s.child_flow_id = i.flow_id
LEFT JOIN gate_openings o ON o.ticket_id = i.ticket_id AND o.stage_number = i.stage_number
WHERE o.ticket_id IS NULL AND json_extract(i.selection_json, '$.quorum.policyId') IN
    (SELECT policy_id FROM gate_quorum_policy_rules WHERE role_id = ?1);
