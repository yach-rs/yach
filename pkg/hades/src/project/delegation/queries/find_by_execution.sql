SELECT id, result_effect, result_commit, local_materialization_phase, local_ready_root_id
FROM project_delegations WHERE execution_id = ?1;
