-- Execution-keyed effects can exist before the terminal job_records row.
CREATE TABLE job_record_chain_effects (
    execution_id TEXT NOT NULL, -- Original flow execution.
    kind TEXT NOT NULL CHECK (kind IN ('created', 'landed', 'cancelled')), -- Execution chain record kind.
    domain_id TEXT NOT NULL, -- Original executor's personal chain.
    signed_bytes BLOB, -- Immutable exact signature once available.
    event_id TEXT, -- Signed event identity once available.
    submission_state TEXT NOT NULL, -- Includes pending_signing and submission/commit progress.
    PRIMARY KEY (execution_id, kind),
    CHECK ((signed_bytes IS NULL AND event_id IS NULL) OR (signed_bytes IS NOT NULL AND event_id IS NOT NULL))
);

-- Original evidence remains bound to its exact captured root, never a corrected capture.
CREATE TABLE job_record_verification_reports (
    execution_id TEXT NOT NULL, -- Original execution.
    record_root TEXT NOT NULL, -- Exact captured ciphertext root covered by evidence.
    source_domain_id TEXT NOT NULL, -- Original source chain.
    signed_bytes BLOB, -- Original signed report, when locally retained.
    event_id TEXT, -- Original signed report event, when locally retained.
    report_reference BLOB, -- Original report reference for publication, when available.
    source_proof_reference BLOB, -- Original source-domain/certificate proof reference.
    PRIMARY KEY (execution_id, record_root),
    CHECK ((signed_bytes IS NULL AND event_id IS NULL) OR (signed_bytes IS NOT NULL AND event_id IS NOT NULL))
);
