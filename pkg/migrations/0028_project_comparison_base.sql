CREATE TABLE project_comparison_base (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id),
    branch_ref TEXT,
    provenance TEXT NOT NULL
);
