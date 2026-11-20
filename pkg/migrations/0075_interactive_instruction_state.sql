ALTER TABLE ticket_interactive_sessions ADD COLUMN instruction_state TEXT NULL CHECK (instruction_state IN ('ready', 'claimed', 'sent', 'unknown'));
