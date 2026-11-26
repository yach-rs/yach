CREATE TABLE reviews (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    request TEXT NOT NULL,
    result TEXT NOT NULL DEFAULT 'pending' CHECK (result IN ('pending', 'pass', 'fail')),
    requested_at INTEGER NOT NULL,
    finalized_at INTEGER
);

CREATE INDEX reviews_ticket_id ON reviews(ticket_id);

CREATE TABLE review_tasks (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    task_id TEXT NOT NULL,
    PRIMARY KEY (review_id, position)
);

CREATE TABLE review_workbooks (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    workbook_id TEXT NOT NULL,
    PRIMARY KEY (review_id, position)
);

CREATE TABLE review_parents (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    parent_review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    PRIMARY KEY (review_id, position)
);

CREATE INDEX review_parents_parent ON review_parents(parent_review_id);

CREATE TABLE findings (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'agent')),
    actor_provider TEXT,
    actor_name TEXT,
    actor_session_id TEXT,
    title TEXT NOT NULL,
    expected TEXT NOT NULL,
    actual TEXT NOT NULL,
    impact TEXT NOT NULL,
    risk TEXT NOT NULL,
    evidence TEXT NOT NULL,
    remediation_task TEXT,
    revision_marker INTEGER,
    position INTEGER NOT NULL,
    requested_at INTEGER NOT NULL,
    finalized_at INTEGER,
    CHECK (actor_kind != 'user' OR (actor_provider IS NULL AND actor_name IS NULL AND actor_session_id IS NULL))
);

CREATE INDEX findings_review_id ON findings(review_id);

CREATE TABLE decisions (
    finding_id TEXT NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK (sequence >= 1),
    actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'agent')),
    actor_provider TEXT,
    actor_name TEXT,
    actor_session_id TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('fix', 'nofix', 'reject', 'modify')),
    reason TEXT,
    decided_at INTEGER NOT NULL,
    PRIMARY KEY (finding_id, sequence),
    CHECK (actor_kind != 'user' OR (actor_provider IS NULL AND actor_name IS NULL AND actor_session_id IS NULL))
);
