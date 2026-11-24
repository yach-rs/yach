SELECT role_id, required_approvals FROM gate_quorum_policy_rules WHERE policy_id=?1 ORDER BY position;
