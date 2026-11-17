INSERT OR IGNORE INTO ticket_reconciliation_sessions
(ticket_id, stage_number, execution_id, session_id, status, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, 'reserved', unixepoch(), unixepoch());
