ALTER TABLE project_delegations ADD COLUMN result_commit TEXT;
ALTER TABLE project_delegations ADD COLUMN result_transfer_id TEXT;
ALTER TABLE project_delegations ADD COLUMN result_descriptor_json TEXT;
ALTER TABLE project_delegations ADD COLUMN result_ref TEXT;
ALTER TABLE project_delegations ADD COLUMN result_effect TEXT CHECK (result_effect IN ('pending', 'done'));
ALTER TABLE project_delegations ADD COLUMN result_acknowledged INTEGER NOT NULL DEFAULT 0 CHECK (result_acknowledged IN (0, 1));
ALTER TABLE project_delegations ADD COLUMN result_cleanup_done INTEGER NOT NULL DEFAULT 0 CHECK (result_cleanup_done IN (0, 1));
