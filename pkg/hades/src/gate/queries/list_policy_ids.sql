SELECT id FROM gate_quorum_policies WHERE scope_kind = ?1 AND project_id IS ?2 ORDER BY id;
