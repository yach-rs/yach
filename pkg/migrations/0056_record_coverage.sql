CREATE TABLE job_record_coverage (
    execution_id TEXT NOT NULL,
    recipient TEXT NOT NULL,
    issued INTEGER NOT NULL DEFAULT 0 CHECK (issued IN (0, 1)),
    PRIMARY KEY (execution_id, recipient)
);
