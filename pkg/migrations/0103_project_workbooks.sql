CREATE TABLE project_workbooks (
    id TEXT PRIMARY KEY NOT NULL,
    level TEXT NOT NULL CHECK (level IN ('global', 'project')),
    project_id TEXT REFERENCES projects(id),
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK ((level = 'global') = (project_id IS NULL))
);

CREATE INDEX project_workbooks_project ON project_workbooks(project_id);

CREATE TABLE project_workbook_files (
    workbook_id TEXT NOT NULL REFERENCES project_workbooks(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('doc', 'exemplar')),
    location TEXT NOT NULL CHECK (location IN ('vault', 'project')),
    owner TEXT NOT NULL,
    path TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (workbook_id, role, location, owner, path)
);

CREATE INDEX project_workbook_files_document ON project_workbook_files(location, owner, path);

ALTER TABLE bundle_schemas DROP COLUMN archived;

ALTER TABLE ticket_bundle_pins ADD COLUMN workbook_id TEXT;

DELETE FROM workshop_stage_drafts
WHERE shapes_json LIKE '%"entries"%' AND shapes_json NOT LIKE '%"stages"%';
