ALTER TABLE workspace_intents
ADD COLUMN cancel_mode TEXT NOT NULL DEFAULT 'discard';
