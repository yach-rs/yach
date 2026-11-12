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
