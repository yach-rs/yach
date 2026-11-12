CREATE TABLE project_caches (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    label TEXT NOT NULL,
    source TEXT NOT NULL,
    authorized_source TEXT NOT NULL,
    destination TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('link', 'copy'))
);
