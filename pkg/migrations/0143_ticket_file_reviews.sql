CREATE TABLE ticket_file_review_draft_acceptances (
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    path TEXT NOT NULL,
    source_path TEXT,
    accepted_commit TEXT NOT NULL,
    reviewer TEXT NOT NULL,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, path, accepted_commit)
);

CREATE TABLE ticket_file_review_draft_notes (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    path TEXT NOT NULL,
    source_path TEXT,
    anchor_kind TEXT NOT NULL CHECK (anchor_kind IN ('file', 'line')),
    section TEXT,
    side TEXT CHECK (side IN ('old', 'new')),
    line INTEGER,
    old_commit TEXT,
    new_commit TEXT,
    body TEXT NOT NULL,
    author TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK ((anchor_kind = 'file' AND section IS NULL AND side IS NULL AND line IS NULL
            AND old_commit IS NULL AND new_commit IS NULL)
        OR (anchor_kind = 'line' AND side IS NOT NULL
            AND line IS NOT NULL AND line > 0 AND old_commit IS NOT NULL AND new_commit IS NOT NULL))
);

CREATE INDEX ticket_file_review_draft_notes_ticket ON ticket_file_review_draft_notes(ticket_id);

CREATE TABLE ticket_file_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    reviewer TEXT NOT NULL,
    submitted_at INTEGER NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('approve', 'request_changes', 'comment')),
    summary TEXT NOT NULL,
    revision TEXT NOT NULL,
    changed_count INTEGER NOT NULL CHECK (changed_count >= 0),
    accepted_count INTEGER NOT NULL CHECK (accepted_count >= 0),
    remaining_count INTEGER NOT NULL CHECK (remaining_count >= 0)
);

CREATE INDEX ticket_file_reviews_ticket ON ticket_file_reviews(ticket_id, submitted_at);

CREATE TABLE ticket_file_review_submitted_notes (
    review_id TEXT NOT NULL REFERENCES ticket_file_reviews(id),
    id TEXT NOT NULL,
    path TEXT NOT NULL,
    source_path TEXT,
    anchor_kind TEXT NOT NULL CHECK (anchor_kind IN ('file', 'line')),
    section TEXT,
    side TEXT CHECK (side IN ('old', 'new')),
    line INTEGER,
    old_commit TEXT,
    new_commit TEXT,
    body TEXT NOT NULL,
    author TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, id),
    CHECK ((anchor_kind = 'file' AND section IS NULL AND side IS NULL AND line IS NULL
            AND old_commit IS NULL AND new_commit IS NULL)
        OR (anchor_kind = 'line' AND side IS NOT NULL
            AND line IS NOT NULL AND line > 0 AND old_commit IS NOT NULL AND new_commit IS NOT NULL))
);

CREATE TABLE ticket_file_review_submitted_acceptances (
    review_id TEXT NOT NULL REFERENCES ticket_file_reviews(id),
    path TEXT NOT NULL,
    source_path TEXT,
    accepted_commit TEXT NOT NULL,
    reviewer TEXT NOT NULL,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, path, accepted_commit)
);

CREATE TABLE ticket_file_review_submitted_reasons (
    review_id TEXT NOT NULL REFERENCES ticket_file_reviews(id),
    reason_key TEXT NOT NULL,
    PRIMARY KEY (review_id, reason_key)
);

CREATE TRIGGER ticket_file_review_no_update BEFORE UPDATE ON ticket_file_reviews
BEGIN
    SELECT RAISE(ABORT, 'submitted file review is immutable');
END;

CREATE TRIGGER ticket_file_review_no_delete BEFORE DELETE ON ticket_file_reviews
BEGIN
    SELECT RAISE(ABORT, 'submitted file review is permanent');
END;

CREATE TRIGGER ticket_file_review_submitted_notes_no_update BEFORE UPDATE ON ticket_file_review_submitted_notes
BEGIN
    SELECT RAISE(ABORT, 'submitted file review note is immutable');
END;

CREATE TRIGGER ticket_file_review_submitted_notes_no_delete BEFORE DELETE ON ticket_file_review_submitted_notes
BEGIN
    SELECT RAISE(ABORT, 'submitted file review note is permanent');
END;

CREATE TRIGGER ticket_file_review_submitted_acceptances_no_update BEFORE UPDATE ON ticket_file_review_submitted_acceptances
BEGIN
    SELECT RAISE(ABORT, 'submitted file review acceptance is immutable');
END;

CREATE TRIGGER ticket_file_review_submitted_acceptances_no_delete BEFORE DELETE ON ticket_file_review_submitted_acceptances
BEGIN
    SELECT RAISE(ABORT, 'submitted file review acceptance is permanent');
END;

CREATE TRIGGER ticket_file_review_submitted_reasons_no_update BEFORE UPDATE ON ticket_file_review_submitted_reasons
BEGIN
    SELECT RAISE(ABORT, 'submitted file review reason is immutable');
END;

CREATE TRIGGER ticket_file_review_submitted_reasons_no_delete BEFORE DELETE ON ticket_file_review_submitted_reasons
BEGIN
    SELECT RAISE(ABORT, 'submitted file review reason is permanent');
END;
