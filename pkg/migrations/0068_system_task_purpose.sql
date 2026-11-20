ALTER TABLE project_tasks ADD COLUMN purpose TEXT;
ALTER TABLE project_tasks ADD COLUMN provision_state TEXT;
CREATE UNIQUE INDEX project_tasks_system_purpose ON project_tasks(project_id, purpose) WHERE purpose IS NOT NULL;
