SELECT project_id, flow_id
FROM project_tasks
WHERE owner_machine = ?1
  AND source_binding IS NOT NULL
  AND source_activation IS NOT NULL
  AND source_activation <> '"active"'
  AND handoff_target IS NULL
  AND purpose IS NULL;
