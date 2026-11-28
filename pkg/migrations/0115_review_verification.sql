CREATE TABLE review_verifications (
    review_id TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    finding_id TEXT NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
    PRIMARY KEY (review_id, finding_id)
);
CREATE INDEX review_verifications_finding ON review_verifications(finding_id);
