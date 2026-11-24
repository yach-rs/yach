SELECT kind, enabled, description, repeats FROM ticket_bundle_slots
WHERE ticket_id = ?1 ORDER BY position, kind
