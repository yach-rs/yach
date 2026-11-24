SELECT flow_id, permission_set_id, granted
FROM flow_permission_grants
WHERE flow_id = ?1
ORDER BY permission_set_id;
