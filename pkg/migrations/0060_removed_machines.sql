CREATE TABLE removed_machines (machine_id TEXT PRIMARY KEY NOT NULL, issuer TEXT);
CREATE INDEX removed_machines_issuer ON removed_machines (issuer);
