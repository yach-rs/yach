INSERT INTO received_changes
    (collective_domain_id, change_id, descriptor, envelopes, committed_height, pin_name, cache_state)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
ON CONFLICT (collective_domain_id, change_id) DO UPDATE SET
    descriptor = excluded.descriptor,
    envelopes = excluded.envelopes,
    committed_height = excluded.committed_height,
    pin_name = excluded.pin_name,
    cache_state = excluded.cache_state;
