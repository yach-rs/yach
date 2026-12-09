CREATE TABLE ticket_archive_index (
    ticket_id TEXT PRIMARY KEY NOT NULL REFERENCES ticket_archives(ticket_id),
    artifact_locator TEXT NOT NULL,
    artifact_digest TEXT NOT NULL,
    change_id TEXT NOT NULL UNIQUE,
    source_unreadable INTEGER NOT NULL DEFAULT 0 CHECK (source_unreadable IN (0, 1)),
    destructive_failed INTEGER NOT NULL DEFAULT 0 CHECK (destructive_failed IN (0, 1)),
    sessions_done INTEGER NOT NULL DEFAULT 0 CHECK (sessions_done IN (0, 1)),
    ticket_data_done INTEGER NOT NULL DEFAULT 0 CHECK (ticket_data_done IN (0, 1)),
    documents_done INTEGER NOT NULL DEFAULT 0 CHECK (documents_done IN (0, 1)),
    tasks_done INTEGER NOT NULL DEFAULT 0 CHECK (tasks_done IN (0, 1)),
    reviews_done INTEGER NOT NULL DEFAULT 0 CHECK (reviews_done IN (0, 1)),
    builds_done INTEGER NOT NULL DEFAULT 0 CHECK (builds_done IN (0, 1)),
    staging_done INTEGER NOT NULL DEFAULT 0 CHECK (staging_done IN (0, 1))
);

CREATE TABLE ticket_archive_changes (
    change_id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    kind TEXT NOT NULL CHECK (kind IN ('private', 'collaborator')),
    content_digest TEXT NOT NULL,
    domain TEXT NOT NULL,
    descriptor TEXT,
    blob_hash TEXT,
    format_version INTEGER NOT NULL CHECK (format_version > 0),
    signed_bytes BLOB,
    event_id TEXT,
    state TEXT NOT NULL DEFAULT 'none' CHECK (state IN ('none', 'pending-signing', 'pending-submission', 'pending-commit', 'committed')),
    UNIQUE (ticket_id, kind, content_digest),
    CHECK (state = 'none' OR descriptor IS NOT NULL),
    CHECK (state NOT IN ('pending-submission', 'pending-commit', 'committed') OR
           (blob_hash IS NOT NULL AND signed_bytes IS NOT NULL AND event_id IS NOT NULL))
);

CREATE UNIQUE INDEX ticket_archive_one_private_change ON ticket_archive_changes(ticket_id)
WHERE kind = 'private';

CREATE TRIGGER ticket_archive_change_insert_guard BEFORE INSERT ON ticket_archive_changes
WHEN NEW.state <> 'none' OR NEW.signed_bytes IS NOT NULL OR NEW.event_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'ticket archive change must start unregistered');
END;

CREATE TRIGGER ticket_archive_change_update_guard BEFORE UPDATE ON ticket_archive_changes
WHEN NEW.change_id <> OLD.change_id OR NEW.ticket_id <> OLD.ticket_id
  OR NEW.kind <> OLD.kind OR NEW.content_digest <> OLD.content_digest
  OR NEW.domain <> OLD.domain
  OR (OLD.descriptor IS NOT NULL AND NEW.descriptor IS NOT OLD.descriptor)
  OR NEW.format_version <> OLD.format_version
  OR (OLD.blob_hash IS NOT NULL AND NEW.blob_hash IS NOT OLD.blob_hash)
  OR (OLD.signed_bytes IS NOT NULL AND NEW.signed_bytes IS NOT OLD.signed_bytes)
  OR (OLD.event_id IS NOT NULL AND NEW.event_id IS NOT OLD.event_id)
  OR CASE NEW.state
       WHEN 'none' THEN 0 WHEN 'pending-signing' THEN 1 WHEN 'pending-submission' THEN 2
       WHEN 'pending-commit' THEN 3 WHEN 'committed' THEN 4 ELSE -1 END
     < CASE OLD.state
       WHEN 'none' THEN 0 WHEN 'pending-signing' THEN 1 WHEN 'pending-submission' THEN 2
       WHEN 'pending-commit' THEN 3 WHEN 'committed' THEN 4 ELSE -1 END
  OR CASE NEW.state
       WHEN 'none' THEN 0 WHEN 'pending-signing' THEN 1 WHEN 'pending-submission' THEN 2
       WHEN 'pending-commit' THEN 3 WHEN 'committed' THEN 4 ELSE -1 END
     > CASE OLD.state
       WHEN 'none' THEN 0 WHEN 'pending-signing' THEN 1 WHEN 'pending-submission' THEN 2
       WHEN 'pending-commit' THEN 3 WHEN 'committed' THEN 4 ELSE -1 END + 1
BEGIN
    SELECT RAISE(ABORT, 'ticket archive registration cannot move backward or skip a step');
END;

CREATE TRIGGER ticket_archive_change_no_delete BEFORE DELETE ON ticket_archive_changes
BEGIN
    SELECT RAISE(ABORT, 'ticket archive change is permanent');
END;

CREATE TRIGGER ticket_archive_index_insert_guard BEFORE INSERT ON ticket_archive_index
WHEN NOT EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = NEW.ticket_id AND finalized = 0)
  OR NEW.sessions_done <> 0 OR NEW.ticket_data_done <> 0 OR NEW.documents_done <> 0
  OR NEW.tasks_done <> 0 OR NEW.reviews_done <> 0 OR NEW.builds_done <> 0 OR NEW.staging_done <> 0
BEGIN
    SELECT RAISE(ABORT, 'ticket archive index must start before purge');
END;

CREATE TRIGGER ticket_archive_index_no_rewind BEFORE UPDATE ON ticket_archive_index
WHEN NEW.ticket_id <> OLD.ticket_id OR NEW.artifact_locator <> OLD.artifact_locator
  OR NEW.artifact_digest <> OLD.artifact_digest OR NEW.change_id <> OLD.change_id
  OR NEW.source_unreadable < OLD.source_unreadable
  OR NEW.sessions_done < OLD.sessions_done OR NEW.ticket_data_done < OLD.ticket_data_done
  OR NEW.documents_done < OLD.documents_done OR NEW.tasks_done < OLD.tasks_done
  OR NEW.reviews_done < OLD.reviews_done OR NEW.builds_done < OLD.builds_done
  OR NEW.staging_done < OLD.staging_done
BEGIN
    SELECT RAISE(ABORT, 'ticket archive index cannot move backward');
END;

CREATE TRIGGER ticket_archive_sessions_done_guard BEFORE UPDATE OF sessions_done ON ticket_archive_index
WHEN OLD.sessions_done = 0 AND NEW.sessions_done = 1 AND EXISTS (
    SELECT 1 FROM ticket_archive_sessions WHERE ticket_id = NEW.ticket_id AND cancelled = 0
)
BEGIN
    SELECT RAISE(ABORT, 'ticket archive sessions are not purged');
END;

CREATE TRIGGER ticket_archive_index_no_delete BEFORE DELETE ON ticket_archive_index
BEGIN
    SELECT RAISE(ABORT, 'ticket archive index is permanent');
END;

CREATE TRIGGER ticket_archive_session_cancel_guard BEFORE UPDATE OF cancelled ON ticket_archive_sessions
WHEN NEW.cancelled < OLD.cancelled OR (OLD.cancelled = 0 AND NEW.cancelled = 1 AND NOT EXISTS (
    SELECT 1 FROM ticket_archive_index i JOIN ticket_archives a ON a.ticket_id = i.ticket_id
    WHERE i.ticket_id = NEW.ticket_id AND a.finalized = 0 AND i.sessions_done = 0
))
BEGIN
    SELECT RAISE(ABORT, 'ticket archive session transition is invalid');
END;

CREATE TRIGGER ticket_archive_stopped_guard BEFORE UPDATE OF sessions_stopped ON ticket_archives
WHEN NEW.sessions_stopped < OLD.sessions_stopped OR (OLD.sessions_stopped = 0 AND NEW.sessions_stopped = 1
 AND NOT EXISTS (SELECT 1 FROM ticket_archive_index WHERE ticket_id = NEW.ticket_id AND sessions_done = 1))
BEGIN
    SELECT RAISE(ABORT, 'ticket archive sessions are not purged');
END;

DROP TRIGGER ticket_archive_requires_stopped_sessions;
CREATE TRIGGER ticket_archive_requires_stopped_sessions BEFORE UPDATE OF finalized ON ticket_archives
WHEN OLD.finalized = 0 AND NEW.finalized = 1 AND NOT EXISTS (
    SELECT 1 FROM ticket_archive_index i WHERE i.ticket_id = NEW.ticket_id
      AND i.sessions_done = 1 AND i.ticket_data_done = 1 AND i.documents_done = 1
      AND i.tasks_done = 1 AND i.reviews_done = 1 AND i.builds_done = 1 AND i.staging_done = 1
      AND i.destructive_failed = 0
)
BEGIN
    SELECT RAISE(ABORT, 'ticket archive purge is incomplete');
END;

DROP TRIGGER archived_value_no_delete;
CREATE TRIGGER archived_value_no_delete BEFORE DELETE ON ticket_values
WHEN EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = OLD.ticket_id)
 AND NOT EXISTS (
    SELECT 1 FROM ticket_archive_index i JOIN ticket_archives a ON a.ticket_id = i.ticket_id
    WHERE i.ticket_id = OLD.ticket_id AND a.finalized = 0 AND i.ticket_data_done = 0
 )
BEGIN
    SELECT RAISE(ABORT, 'archived ticket is immutable');
END;
