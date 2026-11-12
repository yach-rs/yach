ALTER TABLE tickets ADD COLUMN creation_key TEXT;
CREATE UNIQUE INDEX tickets_project_creation_key ON tickets(project_id, creation_key);
