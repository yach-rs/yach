DELETE FROM routine_source_retirements
WHERE routine_id = ?1 AND source_kind = ?2 AND receiving_machine_id = ?3
  AND source_id = ?4 AND generation = ?5 AND revision = ?6;
