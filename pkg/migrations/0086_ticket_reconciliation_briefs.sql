CREATE TABLE ticket_reconciliation_briefs (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    execution_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('ready', 'claimed', 'sent')),
    claim_baseline INTEGER,
    claimed_text TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, stage_number, execution_id)
);

DROP TABLE ticket_reconciliation_sessions;
