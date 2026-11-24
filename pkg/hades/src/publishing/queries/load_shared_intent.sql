SELECT collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
       frozen_intent, phase, revision, event_id, signed_bytes
FROM publishing_shared_intents WHERE operation_id = ?1;
