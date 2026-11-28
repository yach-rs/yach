ALTER TABLE todo_todos ADD COLUMN cancelled INTEGER NOT NULL DEFAULT 0 CHECK (cancelled IN (0, 1));
ALTER TABLE todo_todos ADD COLUMN superseded_by TEXT CHECK (superseded_by IS NULL OR (cancelled = 1 AND superseded_by != id));
