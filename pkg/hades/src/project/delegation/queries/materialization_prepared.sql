UPDATE project_delegations SET local_materialization_phase = 'prepared'
WHERE id = ?1 AND local_materialization_phase IN ('absent', 'prepared');
