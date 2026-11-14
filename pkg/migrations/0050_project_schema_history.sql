CREATE TABLE project_schema_history (
    project_id TEXT NOT NULL REFERENCES projects(id),
    version_id INTEGER NOT NULL CHECK (version_id > 0),
    schemas_json TEXT NOT NULL CHECK (json_valid(schemas_json)),
    PRIMARY KEY (project_id, version_id)
);

-- Existing projects have one baseline, not reconstructed historical revisions.
INSERT INTO project_schema_history (project_id, version_id, schemas_json)
SELECT p.id, 1, COALESCE((
    SELECT json_group_object(name, json(schema_json))
    FROM (SELECT name, schema_json FROM project_slot_definitions WHERE project_id = p.id ORDER BY name)
), '{}') FROM projects p;

CREATE TRIGGER project_schema_baseline AFTER INSERT ON projects BEGIN
    INSERT INTO project_schema_history VALUES (NEW.id, 1, '{}');
END;

CREATE TRIGGER project_schema_insert AFTER INSERT ON project_slot_definitions BEGIN
    INSERT INTO project_schema_history
    SELECT NEW.project_id, COALESCE(MAX(version_id), 0) + 1, (
        SELECT json_group_object(name, json(schema_json))
        FROM (SELECT name, schema_json FROM project_slot_definitions WHERE project_id = NEW.project_id ORDER BY name)
    ) FROM project_schema_history WHERE project_id = NEW.project_id;
END;

CREATE TRIGGER project_schema_update AFTER UPDATE OF schema_json ON project_slot_definitions
WHEN OLD.schema_json IS NOT NEW.schema_json BEGIN
    INSERT INTO project_schema_history
    SELECT NEW.project_id, COALESCE(MAX(version_id), 0) + 1, (
        SELECT json_group_object(name, json(schema_json))
        FROM (SELECT name, schema_json FROM project_slot_definitions WHERE project_id = NEW.project_id ORDER BY name)
    ) FROM project_schema_history WHERE project_id = NEW.project_id;
END;

CREATE TRIGGER project_schema_identity_immutable BEFORE UPDATE OF project_id, name ON project_slot_definitions
WHEN OLD.project_id IS NOT NEW.project_id OR OLD.name IS NOT NEW.name BEGIN
    SELECT RAISE(ABORT, 'project slot identity is immutable');
END;

CREATE TRIGGER project_schema_delete AFTER DELETE ON project_slot_definitions BEGIN
    INSERT INTO project_schema_history
    SELECT OLD.project_id, COALESCE(MAX(version_id), 0) + 1, (
        SELECT json_group_object(name, json(schema_json))
        FROM (SELECT name, schema_json FROM project_slot_definitions WHERE project_id = OLD.project_id ORDER BY name)
    ) FROM project_schema_history WHERE project_id = OLD.project_id;
END;

CREATE TRIGGER project_schema_history_no_update BEFORE UPDATE ON project_schema_history BEGIN
    SELECT RAISE(ABORT, 'project schema revisions are immutable');
END;
CREATE TRIGGER project_schema_history_no_delete BEFORE DELETE ON project_schema_history BEGIN
    SELECT RAISE(ABORT, 'project schema revisions are immutable');
END;
