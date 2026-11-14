CREATE TABLE project_delegations (
    id TEXT PRIMARY KEY NOT NULL,
    manifest TEXT NOT NULL,
    phase TEXT NOT NULL,
    execution_id TEXT,
    record_read_revoked INTEGER NOT NULL DEFAULT 0 CHECK (record_read_revoked IN (0, 1))
);

CREATE TRIGGER project_delegation_manifest_immutable
BEFORE UPDATE OF id, manifest ON project_delegations
BEGIN
    SELECT RAISE(ABORT, 'immutable delegation manifest');
END;

CREATE TRIGGER project_delegation_no_grant_reinstatement
BEFORE UPDATE OF record_read_revoked ON project_delegations
WHEN OLD.record_read_revoked = 1 AND NEW.record_read_revoked != 1
BEGIN
    SELECT RAISE(ABORT, 'revoked delegation grant');
END;

CREATE TRIGGER project_delegation_execution_immutable
BEFORE UPDATE OF execution_id ON project_delegations
WHEN OLD.execution_id IS NOT NULL AND NEW.execution_id IS NOT OLD.execution_id
BEGIN
    SELECT RAISE(ABORT, 'immutable delegation execution');
END;

CREATE TRIGGER project_delegation_no_delete
BEFORE DELETE ON project_delegations
BEGIN
    SELECT RAISE(ABORT, 'immutable delegation');
END;
