ALTER TABLE project_tasks ADD COLUMN owner_machine TEXT;
ALTER TABLE project_tasks ADD COLUMN fence_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE project_tasks ADD COLUMN handoff_target TEXT;
ALTER TABLE project_tasks ADD COLUMN handoff_generation INTEGER;
ALTER TABLE project_tasks ADD COLUMN handoff_attempts INTEGER;
ALTER TABLE project_tasks ADD COLUMN handoff_next_at INTEGER;
ALTER TABLE project_tasks ADD COLUMN handoff_payload_json TEXT;
ALTER TABLE project_tasks ADD COLUMN adopt_state TEXT;
