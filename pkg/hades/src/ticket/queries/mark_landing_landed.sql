UPDATE ticket_landing_dispositions SET landing_effect = 'landed' WHERE execution_id = ?1 AND landing_effect = 'pending';
