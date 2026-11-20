INSERT OR IGNORE INTO ticket_reconciliation_briefs
    (ticket_id, stage_number, execution_id, state, updated_at)
VALUES (?1, ?2, ?3, 'ready', unixepoch());
