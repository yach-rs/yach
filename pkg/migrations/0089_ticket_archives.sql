CREATE TABLE ticket_archives (
    ticket_id TEXT PRIMARY KEY NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    finalized INTEGER NOT NULL DEFAULT 0 CHECK (finalized IN (0, 1)),
    sessions_stopped INTEGER NOT NULL DEFAULT 0 CHECK (sessions_stopped IN (0, 1)),
    CHECK (finalized = 0 OR sessions_stopped = 1)
);

CREATE TABLE ticket_archive_sessions (
    ticket_id TEXT NOT NULL REFERENCES ticket_archives(ticket_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    cancelled INTEGER NOT NULL DEFAULT 0 CHECK (cancelled IN (0, 1)),
    PRIMARY KEY (ticket_id, session_id)
);

CREATE TRIGGER gate_decisions_ticket_insert_guard BEFORE INSERT ON gate_decisions
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
  OR EXISTS (SELECT 1 FROM tickets WHERE id = NEW.ticket_id AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_decisions_ticket_update_guard BEFORE UPDATE ON gate_decisions
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id IN (OLD.ticket_id, NEW.ticket_id))
  OR EXISTS (SELECT 1 FROM tickets WHERE id IN (OLD.ticket_id, NEW.ticket_id) AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_votes_ticket_insert_guard BEFORE INSERT ON gate_votes
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
  OR EXISTS (SELECT 1 FROM tickets WHERE id = NEW.ticket_id AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_votes_ticket_update_guard BEFORE UPDATE ON gate_votes
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id IN (OLD.ticket_id, NEW.ticket_id))
  OR EXISTS (SELECT 1 FROM tickets WHERE id IN (OLD.ticket_id, NEW.ticket_id) AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_openings_ticket_insert_guard BEFORE INSERT ON gate_openings
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
  OR EXISTS (SELECT 1 FROM tickets WHERE id = NEW.ticket_id AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_openings_ticket_update_guard BEFORE UPDATE ON gate_openings
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id IN (OLD.ticket_id, NEW.ticket_id))
  OR EXISTS (SELECT 1 FROM tickets WHERE id IN (OLD.ticket_id, NEW.ticket_id) AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_instances_ticket_insert_guard BEFORE INSERT ON gate_instances
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
  OR EXISTS (SELECT 1 FROM tickets WHERE id = NEW.ticket_id AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER gate_instances_ticket_update_guard BEFORE UPDATE ON gate_instances
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id IN (OLD.ticket_id, NEW.ticket_id))
  OR EXISTS (SELECT 1 FROM tickets WHERE id IN (OLD.ticket_id, NEW.ticket_id) AND state <> '"active"')
BEGIN
    SELECT RAISE(ABORT, 'ticket gate is inactive');
END;

CREATE TRIGGER archived_sonya_no_insert BEFORE INSERT ON sonya_scope_sessions
WHEN NEW.scope_kind = 'ticket' AND EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_interactive_no_insert BEFORE INSERT ON ticket_interactive_sessions
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_interactive_no_rebind BEFORE UPDATE OF session_id, ticket_id ON ticket_interactive_sessions
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id OR ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_reconciliation_no_insert BEFORE INSERT ON ticket_reconciliation_briefs
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_reconciliation_no_update BEFORE UPDATE ON ticket_reconciliation_briefs
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id OR ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_delegated_session_no_insert BEFORE INSERT ON delegated_sessions
WHEN EXISTS (
    SELECT 1 FROM ticket_stages s JOIN ticket_archives a ON a.ticket_id = s.ticket_id
    WHERE s.delegation_id = NEW.delegation_id
)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_sonya_no_rebind BEFORE UPDATE OF session_id, ticket_id ON sonya_scope_sessions
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id OR ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER ticket_archive_no_reopen BEFORE UPDATE OF finalized ON ticket_archives
WHEN OLD.finalized = 1 AND NEW.finalized <> 1
BEGIN
    SELECT RAISE(ABORT, 'ticket archive is permanent');
END;

CREATE TRIGGER ticket_archive_requires_stopped_sessions BEFORE UPDATE OF finalized ON ticket_archives
WHEN NEW.finalized = 1 AND NEW.sessions_stopped = 0
BEGIN
    SELECT RAISE(ABORT, 'ticket archive sessions are not stopped');
END;

CREATE TRIGGER archived_ticket_no_update BEFORE UPDATE ON tickets
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.id AND finalized = 1)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_stage_no_update BEFORE UPDATE ON ticket_stages
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id AND finalized = 1)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_stage_no_insert BEFORE INSERT ON ticket_stages
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_value_no_insert BEFORE INSERT ON ticket_values
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_value_no_update BEFORE UPDATE ON ticket_values
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;

CREATE TRIGGER archived_value_no_delete BEFORE DELETE ON ticket_values
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id)
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;
