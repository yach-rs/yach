CREATE TABLE permission_sets (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    is_platform_default INTEGER NOT NULL CHECK (is_platform_default IN (0, 1)),
    created_at INTEGER NOT NULL
);

CREATE TABLE flow_permission_grants (
    flow_id TEXT NOT NULL,
    permission_set_id TEXT NOT NULL REFERENCES permission_sets(id) ON DELETE CASCADE,
    granted INTEGER NOT NULL CHECK (granted IN (0, 1)),
    PRIMARY KEY (flow_id, permission_set_id)
);

INSERT INTO permission_sets (id, name, is_platform_default, created_at) VALUES
    ('read-only', 'read-only', 1, 0),
    ('build', 'build', 1, 0),
    ('forge-write', 'forge-write', 1, 0),
    ('registry-publish', 'registry-publish', 1, 0),
    ('destructive-git', 'destructive-git', 1, 0);
