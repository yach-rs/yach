INSERT INTO routine_source_retirements
    (project_id, routine_id, source_kind, receiving_machine_id, source_id, source_binding, generation, revision)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
ON CONFLICT (routine_id, source_kind, receiving_machine_id, source_id) DO UPDATE SET
    project_id = excluded.project_id,
    source_binding = excluded.source_binding,
    generation = excluded.generation,
    revision = excluded.revision
WHERE (excluded.generation, excluded.revision) > (routine_source_retirements.generation, routine_source_retirements.revision);
