ALTER TABLE ticket_merge_back ADD COLUMN automated_session_id TEXT;
CREATE UNIQUE INDEX ticket_merge_back_automated_session ON ticket_merge_back(automated_session_id);
