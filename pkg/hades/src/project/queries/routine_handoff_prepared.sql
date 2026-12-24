UPDATE project_tasks SET handoff_prepared_revision = COALESCE(handoff_prepared_revision, ?5)
WHERE project_id = ?1 AND flow_id = ?2 AND handoff_target = ?3 AND handoff_generation = ?4
  AND handoff_payload_json = ?6 AND owner_machine = ?7 AND (handoff_prepared_revision IS NULL OR handoff_prepared_revision <= ?5)
RETURNING handoff_prepared_revision;
