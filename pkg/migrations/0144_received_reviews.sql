CREATE TABLE received_review_draft_acceptances (
    collective_domain_id TEXT NOT NULL,
    change_id TEXT NOT NULL,
    path TEXT NOT NULL,
    accepted_commit TEXT NOT NULL,
    author TEXT NOT NULL,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (collective_domain_id, change_id, path, accepted_commit)
);

CREATE TABLE received_review_draft_notes (
    id TEXT PRIMARY KEY NOT NULL,
    collective_domain_id TEXT NOT NULL,
    change_id TEXT NOT NULL,
    committed_height TEXT NOT NULL,
    artifact_digest TEXT NOT NULL,
    unit TEXT NOT NULL,
    anchor_kind TEXT NOT NULL CHECK (anchor_kind IN ('file', 'line')),
    stage INTEGER,
    patch_index INTEGER,
    section_index INTEGER,
    side TEXT CHECK (side IN ('old', 'new')),
    line INTEGER,
    body TEXT NOT NULL,
    author TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK ((anchor_kind = 'file' AND stage IS NULL AND patch_index IS NULL AND section_index IS NULL AND side IS NULL AND line IS NULL)
        OR (anchor_kind = 'line' AND stage IS NOT NULL AND stage >= 0 AND patch_index IS NOT NULL AND patch_index >= 0
            AND section_index IS NOT NULL AND section_index >= 0 AND side IS NOT NULL AND line IS NOT NULL AND line > 0))
);

CREATE TABLE received_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    collective_domain_id TEXT NOT NULL,
    change_id TEXT NOT NULL,
    committed_height TEXT NOT NULL,
    artifact_digest TEXT NOT NULL,
    reviewer TEXT NOT NULL,
    submitted_at INTEGER NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('approve', 'request_changes', 'comment')),
    summary TEXT NOT NULL,
    head_commit TEXT,
    changed_count INTEGER NOT NULL CHECK (changed_count >= 0),
    accepted_count INTEGER NOT NULL CHECK (accepted_count >= 0),
    remaining_count INTEGER NOT NULL CHECK (remaining_count >= 0)
);

CREATE TABLE received_review_submitted_notes (
    review_id TEXT NOT NULL REFERENCES received_reviews(id),
    id TEXT NOT NULL,
    unit TEXT NOT NULL,
    anchor_kind TEXT NOT NULL CHECK (anchor_kind IN ('file', 'line')),
    stage INTEGER,
    patch_index INTEGER,
    section_index INTEGER,
    side TEXT CHECK (side IN ('old', 'new')),
    line INTEGER,
    body TEXT NOT NULL,
    author TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, id),
    CHECK ((anchor_kind = 'file' AND stage IS NULL AND patch_index IS NULL AND section_index IS NULL AND side IS NULL AND line IS NULL)
        OR (anchor_kind = 'line' AND stage IS NOT NULL AND stage >= 0 AND patch_index IS NOT NULL AND patch_index >= 0
            AND section_index IS NOT NULL AND section_index >= 0 AND side IS NOT NULL AND line IS NOT NULL AND line > 0))
);

CREATE TABLE received_review_submitted_acceptances (
    review_id TEXT NOT NULL REFERENCES received_reviews(id),
    path TEXT NOT NULL,
    accepted_commit TEXT NOT NULL,
    author TEXT NOT NULL,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, path, accepted_commit)
);

CREATE TABLE received_review_submitted_reasons (
    review_id TEXT NOT NULL REFERENCES received_reviews(id),
    reason_key TEXT NOT NULL,
    PRIMARY KEY (review_id, reason_key)
);

CREATE TABLE received_review_registrations (
    registration_id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES received_reviews(id),
    collective_domain_id TEXT NOT NULL,
    owner TEXT NOT NULL,
    publisher TEXT NOT NULL,
    certificate_revision INTEGER NOT NULL CHECK (certificate_revision >= 0),
    reviewed_change_id TEXT NOT NULL,
    committed_height TEXT NOT NULL,
    artifact_digest TEXT NOT NULL,
    registration_body TEXT,
    state TEXT NOT NULL DEFAULT 'none' CHECK (state IN ('none', 'pending-signing', 'pending-submission', 'pending-commit', 'committed')),
    outcome TEXT CHECK (outcome IN ('rejected', 'signing-refused', 'pending')),
    outcome_reason TEXT,
    outcome_at INTEGER,
    signed_record TEXT,
    pin TEXT,
    CHECK ((outcome IS NULL AND outcome_reason IS NULL AND outcome_at IS NULL)
        OR (outcome IS NOT NULL AND outcome_reason IS NOT NULL AND outcome_at IS NOT NULL))
);

CREATE UNIQUE INDEX received_review_one_live_registration
ON received_review_registrations(review_id) WHERE outcome IS NOT 'rejected';

CREATE TRIGGER received_review_registration_guard BEFORE UPDATE ON received_review_registrations
WHEN NEW.registration_id IS NOT OLD.registration_id OR NEW.review_id IS NOT OLD.review_id
    OR NEW.collective_domain_id IS NOT OLD.collective_domain_id OR NEW.owner IS NOT OLD.owner
    OR NEW.publisher IS NOT OLD.publisher OR NEW.certificate_revision IS NOT OLD.certificate_revision
    OR NEW.reviewed_change_id IS NOT OLD.reviewed_change_id OR NEW.committed_height IS NOT OLD.committed_height
    OR NEW.artifact_digest IS NOT OLD.artifact_digest
    OR (OLD.registration_body IS NOT NULL AND NEW.registration_body IS NOT OLD.registration_body)
    OR (NEW.state IS NOT OLD.state AND NOT (
        (OLD.state = 'none' AND NEW.state = 'pending-signing') OR
        (OLD.state = 'pending-signing' AND NEW.state = 'pending-submission') OR
        (OLD.state = 'pending-submission' AND NEW.state = 'pending-commit') OR
        (OLD.state = 'pending-commit' AND NEW.state = 'committed')))
BEGIN SELECT RAISE(ABORT, 'invalid received review registration update'); END;
CREATE TRIGGER received_review_registration_no_delete BEFORE DELETE ON received_review_registrations
BEGIN SELECT RAISE(ABORT, 'received review registration is permanent'); END;

CREATE TRIGGER received_review_no_update BEFORE UPDATE ON received_reviews BEGIN SELECT RAISE(ABORT, 'received review is immutable'); END;
CREATE TRIGGER received_review_no_delete BEFORE DELETE ON received_reviews BEGIN SELECT RAISE(ABORT, 'received review is permanent'); END;
CREATE TRIGGER received_review_notes_no_update BEFORE UPDATE ON received_review_submitted_notes BEGIN SELECT RAISE(ABORT, 'received review note is immutable'); END;
CREATE TRIGGER received_review_notes_no_delete BEFORE DELETE ON received_review_submitted_notes BEGIN SELECT RAISE(ABORT, 'received review note is permanent'); END;
CREATE TRIGGER received_review_acceptances_no_update BEFORE UPDATE ON received_review_submitted_acceptances BEGIN SELECT RAISE(ABORT, 'received review acceptance is immutable'); END;
CREATE TRIGGER received_review_acceptances_no_delete BEFORE DELETE ON received_review_submitted_acceptances BEGIN SELECT RAISE(ABORT, 'received review acceptance is permanent'); END;
CREATE TRIGGER received_review_reasons_no_update BEFORE UPDATE ON received_review_submitted_reasons BEGIN SELECT RAISE(ABORT, 'received review reason is immutable'); END;
CREATE TRIGGER received_review_reasons_no_delete BEFORE DELETE ON received_review_submitted_reasons BEGIN SELECT RAISE(ABORT, 'received review reason is permanent'); END;
