-- Listed rows have not started a download and are not retried at startup.
ALTER TABLE project_received_stories ADD COLUMN listed INTEGER NOT NULL DEFAULT 0 CHECK (listed IN (0, 1));
ALTER TABLE project_received_stories ADD COLUMN seen INTEGER NOT NULL DEFAULT 1 CHECK (seen IN (0, 1));
