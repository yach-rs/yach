CREATE TABLE project_slot_values (
    project_id TEXT NOT NULL,
    name TEXT NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY (project_id, name),
    FOREIGN KEY (project_id, name) REFERENCES project_slot_definitions(project_id, name)
);
