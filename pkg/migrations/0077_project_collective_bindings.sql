-- Project's local binding is a projection, not a membership or grant ledger.
CREATE TABLE project_collective_bindings (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE, -- Local project alias.
    collective_domain_id TEXT NOT NULL UNIQUE, -- Collective chain identity.
    owner_user_id TEXT NOT NULL, -- Genesis owner identity.
    genesis_fingerprint TEXT NOT NULL, -- Immutable genesis pin.
    enabled_state TEXT NOT NULL CHECK (enabled_state IN ('disabled', 'enabling', 'enabled')) -- Local lifecycle.
);
