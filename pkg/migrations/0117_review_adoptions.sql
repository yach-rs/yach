CREATE TABLE review_adopted_findings (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    finding_id TEXT NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
    PRIMARY KEY (review_id, finding_id)
);

CREATE TABLE review_adopted_tasks (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    source_finding_id TEXT NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
    source_index INTEGER NOT NULL,
    target_finding_id TEXT NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
    task_json TEXT NOT NULL,
    PRIMARY KEY (review_id, source_finding_id, source_index)
);
