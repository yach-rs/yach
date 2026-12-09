SELECT change_id, descriptor, envelopes, committed_height, pin_name, cache_state, seen
FROM received_changes
WHERE collective_domain_id = ?1
ORDER BY change_id;
