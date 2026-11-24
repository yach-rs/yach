SELECT i.operation_id, o.provider, i.collective_domain_id, i.origin_owner_user_id,
       i.source_project_id, i.source_ticket_id, i.frozen_intent, i.phase, i.revision,
       i.event_id, i.signed_bytes
FROM publishing_shared_intents AS i
JOIN publishing_operations AS o ON o.id = i.operation_id
WHERE o.provider = 'YachShare' AND (?1 IS NULL OR i.collective_domain_id = ?1)
  AND i.event_id IS NOT NULL
  AND o.status IN ('running', 'uncertain')
  AND i.phase IN ('submission_started', 'pending_uncertain', 'committed', 'rejected')
ORDER BY i.operation_id;
