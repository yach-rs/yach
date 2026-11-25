ALTER TABLE project_local_bindings ADD COLUMN logo_png BLOB;
ALTER TABLE project_local_bindings DROP COLUMN logo_path;
