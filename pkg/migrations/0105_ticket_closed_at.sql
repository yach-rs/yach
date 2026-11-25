ALTER TABLE tickets ADD COLUMN closed_at INTEGER;

-- Tickets already closed take the time their last gate opened, the nearest durable record of closing.
-- Archived tickets are immutable and hidden from every list, so they keep no closing time.
UPDATE tickets SET closed_at = (
    SELECT MAX(opened_at) FROM gate_openings WHERE gate_openings.ticket_id = tickets.id
) WHERE state LIKE '{"closed"%'
AND NOT EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = tickets.id AND finalized = 1);

-- Every write that closes a ticket stamps the time; reopening clears it.
CREATE TRIGGER tickets_closed_at AFTER UPDATE OF state ON tickets
WHEN OLD.state IS NOT NEW.state BEGIN
    UPDATE tickets SET closed_at = CASE WHEN NEW.state LIKE '{"closed"%' THEN unixepoch() END
    WHERE id = NEW.id;
END;
