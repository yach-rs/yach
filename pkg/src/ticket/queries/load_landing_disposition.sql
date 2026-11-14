SELECT decision, landing_effect, basis
FROM ticket_landing_dispositions
WHERE execution_id = ?1
