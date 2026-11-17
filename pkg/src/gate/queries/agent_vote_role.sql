SELECT 1 FROM gate_role_assignments a JOIN gate_quorum_policy_rules r ON r.role_id = a.role_id
WHERE r.policy_id = ?1 AND a.agent_provider = ?2 AND a.agent_name = ?3 LIMIT 1;
