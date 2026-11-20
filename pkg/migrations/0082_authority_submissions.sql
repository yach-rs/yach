-- Source-qualified authority delivery recovery, not a second authority ledger.
CREATE TABLE project_authority_submissions (
    kind TEXT NOT NULL, -- Concrete source-proof transition kind.
    source_domain_id TEXT NOT NULL, -- Proof's original personal chain.
    source_user_id TEXT NOT NULL, -- Proof owner, qualified by source domain.
    source_proof_set BLOB NOT NULL, -- Exact ordered source proof set.
    source_proof_set_id TEXT NOT NULL, -- Stable identity/digest of that exact set.
    target_domain_id TEXT NOT NULL, -- Personal or collective destination chain.
    signed_bytes BLOB, -- Exact signed destination event when available.
    event_id TEXT, -- Stable signed event identity when available.
    status TEXT NOT NULL, -- Signing, submission and commitment recovery state.
    PRIMARY KEY (kind, source_domain_id, source_user_id, source_proof_set_id, target_domain_id),
    CHECK ((signed_bytes IS NULL AND event_id IS NULL) OR (signed_bytes IS NOT NULL AND event_id IS NOT NULL))
);
