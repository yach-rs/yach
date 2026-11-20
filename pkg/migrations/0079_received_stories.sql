-- One row owns one deterministic pin; publication identity is the full five-part scope.
CREATE TABLE project_received_stories (
    collective_domain_id TEXT NOT NULL, -- Publication chain.
    origin_owner_user_id TEXT NOT NULL, -- Publishing owner namespace.
    source_project_id TEXT NOT NULL, -- Origin project, not local alias.
    source_ticket_id TEXT NOT NULL, -- Origin ticket.
    publication_operation_id TEXT NOT NULL, -- Origin publication node-execution operation.
    source_execution_id TEXT NOT NULL, -- Origin record execution.
    source_flow_id TEXT NOT NULL, -- Origin record flow.
    descriptor BLOB NOT NULL, -- Origin-qualified frozen descriptor.
    envelopes BLOB NOT NULL, -- Recipient envelope material for this descriptor.
    last_committed_height INTEGER NOT NULL CHECK (last_committed_height >= 0), -- Last verified chain height.
    cache_state TEXT NOT NULL CHECK (cache_state IN ('pending', 'ready')), -- Ready requires the named pin to exist.
    pin_name TEXT NOT NULL UNIQUE, -- yach-share/<domain>/<owner-qualified publication>/<execution>.
    PRIMARY KEY (collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
        publication_operation_id, source_execution_id)
);
