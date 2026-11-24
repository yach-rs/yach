INSERT INTO publishing_shared_intents
    (operation_id, collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
     publication_operation_id, frozen_intent, phase)
SELECT ?1, ?2, ?3, ?4, ?5, ?1, ?6, 'frozen'
WHERE EXISTS (SELECT 1 FROM publishing_operations WHERE id = ?1 AND status = 'running')
ON CONFLICT DO NOTHING;
