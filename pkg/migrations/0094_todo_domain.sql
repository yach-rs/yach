CREATE TABLE todo_schemas (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    current_revision INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE todo_schema_revisions (
    schema_id TEXT NOT NULL REFERENCES todo_schemas(id),
    revision INTEGER NOT NULL,
    fields TEXT NOT NULL,
    schema TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (schema_id, revision)
);

CREATE TABLE todo_lists (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    schema_id TEXT NOT NULL REFERENCES todo_schemas(id),
    current_revision INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE todo_list_revisions (
    list_id TEXT NOT NULL REFERENCES todo_lists(id),
    revision INTEGER NOT NULL,
    schema_revision INTEGER NOT NULL,
    entries TEXT NOT NULL,
    dependencies TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (list_id, revision)
);

CREATE TABLE todo_schema_projects (
    schema_id TEXT NOT NULL REFERENCES todo_schemas(id),
    project_id TEXT NOT NULL,
    PRIMARY KEY (schema_id, project_id)
);

CREATE INDEX todo_schema_projects_project_id ON todo_schema_projects(project_id);

CREATE TABLE todo_stage_plans (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    plan_id TEXT NOT NULL UNIQUE,
    mode TEXT NOT NULL CHECK (mode IN ('dynamic', 'affixed', 'hybrid')),
    dynamic_schema TEXT,
    affixed TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, stage_number),
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);

CREATE TABLE todo_todos (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('affixed', 'dynamic')),
    title TEXT NOT NULL,
    payload TEXT NOT NULL,
    progress TEXT NOT NULL CHECK (progress IN ('pending', 'claimed', 'submitted', 'approved', 'completed')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);

CREATE INDEX todo_todos_stage ON todo_todos(ticket_id, stage_number);

CREATE TABLE todo_dependencies (
    todo_id TEXT NOT NULL REFERENCES todo_todos(id) ON DELETE CASCADE,
    depends_on TEXT NOT NULL REFERENCES todo_todos(id) ON DELETE CASCADE,
    PRIMARY KEY (todo_id, depends_on)
);

CREATE INDEX todo_dependencies_depends_on ON todo_dependencies(depends_on);
