SELECT kind, enabled, description, repeats, marked FROM ticket_bundle_slots
WHERE ticket_id = ?1 ORDER BY position, kind
