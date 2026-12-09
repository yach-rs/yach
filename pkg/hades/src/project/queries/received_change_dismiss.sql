UPDATE received_changes SET seen = 1 WHERE collective_domain_id = ?1 AND change_id = ?2;
