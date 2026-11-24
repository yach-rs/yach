CREATE TABLE bundle_schemas (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    current_revision INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE bundle_schema_revisions (
    schema_id TEXT NOT NULL REFERENCES bundle_schemas(id),
    revision INTEGER NOT NULL,
    slots TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (schema_id, revision)
);

CREATE TABLE bundle_schema_projects (
    project_id TEXT PRIMARY KEY NOT NULL,
    schema_id TEXT NOT NULL REFERENCES bundle_schemas(id),
    attached_at INTEGER NOT NULL
);

CREATE TABLE ticket_bundle_pins (
    ticket_id TEXT PRIMARY KEY NOT NULL REFERENCES tickets(id),
    pin_state TEXT NOT NULL CHECK (pin_state IN ('pinned', 'unattached', 'unavailable')),
    schema_id TEXT,
    schema_revision INTEGER,
    pinned_at INTEGER NOT NULL
);

CREATE TABLE ticket_bundle_slots (
    ticket_id TEXT NOT NULL REFERENCES ticket_bundle_pins(ticket_id),
    kind TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    description TEXT NOT NULL,
    repeats INTEGER NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, kind)
);

CREATE TABLE ticket_documents (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    content_type TEXT NOT NULL,
    filing_location TEXT NOT NULL CHECK (filing_location IN ('with_ticket', 'in_project_docs')),
    vault_backend_id TEXT,
    filer_agent_name TEXT NOT NULL,
    filer_provider TEXT NOT NULL,
    filer_session_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    current_version INTEGER NOT NULL,
    excerpt TEXT NOT NULL,
    size_estimate INTEGER NOT NULL,
    last_project_revision INTEGER,
    latest_write_outcome TEXT NOT NULL CHECK (latest_write_outcome IN ('none', 'succeeded', 'failed')),
    latest_write_error TEXT,
    latest_write_at INTEGER
);

CREATE TABLE ticket_document_versions (
    document_id TEXT NOT NULL REFERENCES ticket_documents(id),
    version INTEGER NOT NULL,
    content TEXT NOT NULL,
    title TEXT NOT NULL,
    filer_agent_name TEXT NOT NULL,
    filer_provider TEXT NOT NULL,
    filer_session_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    size_estimate INTEGER NOT NULL,
    UNIQUE (document_id, version)
);
