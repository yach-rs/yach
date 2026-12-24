SELECT source_kind, receiving_machine_id, source_id, source_binding, generation, revision
FROM routine_source_retirements WHERE routine_id = ?1;
