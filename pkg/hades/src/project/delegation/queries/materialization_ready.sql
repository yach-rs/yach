UPDATE project_delegations SET local_materialization_phase = 'ready', local_ready_root_id = ?2
WHERE id = ?1 AND (local_materialization_phase = 'prepared'
    OR (local_materialization_phase = 'ready' AND local_ready_root_id = ?2));
