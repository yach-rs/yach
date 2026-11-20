-- A pinned receipt is addressed by collective, invitation, and target, never caller ID alone.
CREATE TABLE project_sharing_invitations (
    collective_domain_id TEXT NOT NULL, -- Inviting collective.
    invitation_id TEXT NOT NULL, -- Invitation identity in that collective.
    target_user_id TEXT NOT NULL, -- Addressed user.
    owner_peer_id TEXT NOT NULL, -- Authenticated owner peer pinned at delivery.
    source_proof BLOB NOT NULL, -- Pinned target source identity proof.
    invitation_bytes BLOB NOT NULL, -- Exact owner-signed invitation evidence.
    decision_bytes BLOB, -- Exact owner decision evidence, when received.
    bootstrap_descriptor BLOB, -- Approved chain descriptor, when delivered.
    genesis_fingerprint TEXT, -- Approved genesis pin.
    expected_snapshot_hash TEXT, -- Independently delivered snapshot pin.
    response_revision INTEGER NOT NULL DEFAULT 0 CHECK (response_revision >= 0), -- CAS revision persisted before effects.
    response_state TEXT NOT NULL DEFAULT 'pending' CHECK (response_state IN ('pending', 'accept', 'dismiss')), -- User response.
    PRIMARY KEY (collective_domain_id, invitation_id, target_user_id),
    CHECK ((bootstrap_descriptor IS NULL AND genesis_fingerprint IS NULL AND expected_snapshot_hash IS NULL)
        OR (bootstrap_descriptor IS NOT NULL AND genesis_fingerprint IS NOT NULL AND expected_snapshot_hash IS NOT NULL))
);

-- Exact personal-chain notices may have multiple revisions per pinned receipt.
CREATE TABLE project_sharing_notice_submissions (
    collective_domain_id TEXT NOT NULL, -- Receipt collective.
    invitation_id TEXT NOT NULL, -- Receipt invitation.
    target_user_id TEXT NOT NULL, -- Receipt target.
    notice_revision INTEGER NOT NULL CHECK (notice_revision >= 0), -- Personal notice revision.
    personal_domain_id TEXT NOT NULL, -- Target personal chain.
    signed_bytes BLOB NOT NULL, -- Exact signed notice for retry.
    event_id TEXT NOT NULL, -- Stable signed event identity.
    phase TEXT NOT NULL, -- Submission and commitment progress.
    PRIMARY KEY (collective_domain_id, invitation_id, target_user_id, notice_revision),
    FOREIGN KEY (collective_domain_id, invitation_id, target_user_id)
        REFERENCES project_sharing_invitations(collective_domain_id, invitation_id, target_user_id) ON DELETE CASCADE
);
