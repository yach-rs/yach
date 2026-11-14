-- Extends the execution-keyed job_records state with the landing ceremony.
-- Rows that predate this migration carry landing_marker = 1 only when the Parquet record is complete;
-- that is NOT evidence that the ceremony (decision, archive, chain submission, ref/copyback) finished.
-- Existing rows therefore start at 'parquet_complete', never at 'done'.

ALTER TABLE job_records ADD COLUMN landing_phase TEXT NOT NULL DEFAULT 'parquet_complete'
    CHECK (landing_phase IN (
        'parquet_complete',
        'awaiting_decision',
        'decided',
        'archived',
        'chain_submitted',
        'local_ref_done',
        'done',
        'cancelled'
    ));

-- Typed immutable decision (accepted | discarded), fixed once recorded; NULL until Ticket decides.
ALTER TABLE job_records ADD COLUMN landing_decision TEXT
    CHECK (landing_decision IN ('accepted', 'discarded'));

-- Immutable archive/record identities and per-phase results, stored as typed JSON.
ALTER TABLE job_records ADD COLUMN landing_identity_json TEXT;
ALTER TABLE job_records ADD COLUMN landing_result_json TEXT;

-- Frozen content-publication descriptor (root, format version, recipient envelopes) owned by the
-- record publisher; NULL until publication is prepared. Replaced only by the publisher's own identity.
ALTER TABLE job_records ADD COLUMN publication_descriptor_json TEXT;

-- Discard retention deadline (unix seconds), frozen once on discard; retries never restart the clock.
ALTER TABLE job_records ADD COLUMN discard_retention_deadline INTEGER;

-- Discard time (unix seconds), written in the same first-decision write as the deadline; NULL unless discarded.
ALTER TABLE job_records ADD COLUMN discarded_at INTEGER;
