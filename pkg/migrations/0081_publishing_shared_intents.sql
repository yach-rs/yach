-- Publishing owns opaque frozen intent and its CAS lifecycle, not Project authorization.
CREATE TABLE publishing_shared_intents (
    operation_id TEXT PRIMARY KEY NOT NULL REFERENCES publishing_operations(id) ON DELETE CASCADE, -- Owning node execution.
    collective_domain_id TEXT NOT NULL, -- Publication chain.
    origin_owner_user_id TEXT NOT NULL, -- Publishing owner namespace.
    source_project_id TEXT NOT NULL, -- Origin project.
    source_ticket_id TEXT NOT NULL, -- Origin ticket.
    publication_operation_id TEXT NOT NULL, -- Node-execution operation in the scoped key.
    frozen_intent BLOB NOT NULL, -- Provider-opaque frozen blob or encoded JSON.
    phase TEXT NOT NULL CHECK (phase IN ('frozen', 'persisted', 'wraps_staged', 'submission_started', 'pending_uncertain', 'committed', 'rejected', 'cancelled_before_submission')), -- Durable effect boundary.
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0), -- Compare-and-set revision.
    event_id TEXT, -- Stable signed chain event identity.
    signed_bytes BLOB, -- Exact signed event reused on retry.
    UNIQUE (collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id, publication_operation_id),
    CHECK (operation_id = publication_operation_id),
    CHECK ((signed_bytes IS NULL AND event_id IS NULL) OR (signed_bytes IS NOT NULL AND event_id IS NOT NULL))
);

-- Each producer pin has exactly one durable intent owner.
CREATE TABLE publishing_shared_pins (
    pin_name TEXT PRIMARY KEY NOT NULL, -- Machine named pin.
    operation_id TEXT NOT NULL REFERENCES publishing_shared_intents(operation_id) ON DELETE CASCADE, -- Owning intent.
    record_root TEXT NOT NULL, -- Frozen ciphertext root retained by this pin.
    UNIQUE (operation_id, record_root)
);

-- Canonical scoped publication and target certificate identify a retained envelope slot.
CREATE TABLE publishing_shared_wraps (
    collective_domain_id TEXT NOT NULL, -- Publication chain.
    origin_owner_user_id TEXT NOT NULL, -- Publishing owner namespace.
    source_project_id TEXT NOT NULL, -- Origin project.
    source_ticket_id TEXT NOT NULL, -- Origin ticket.
    publication_operation_id TEXT NOT NULL, -- Node-execution operation.
    record_root TEXT NOT NULL, -- Frozen ciphertext root.
    target_machine_id TEXT NOT NULL, -- Addressed recipient machine.
    certificate_revision INTEGER NOT NULL CHECK (certificate_revision >= 0), -- Target certificate revision.
    envelope_reference BLOB NOT NULL, -- Opaque committed envelope reference.
    envelope_digest BLOB NOT NULL, -- Digest matched against committed reference.
    envelope_bytes BLOB NOT NULL, -- Exact prepared wrap, reused on retries.
    PRIMARY KEY (collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id,
        publication_operation_id, record_root, target_machine_id, certificate_revision),
    FOREIGN KEY (collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id, publication_operation_id)
        REFERENCES publishing_shared_intents(collective_domain_id, origin_owner_user_id, source_project_id, source_ticket_id, publication_operation_id) ON DELETE CASCADE
);
