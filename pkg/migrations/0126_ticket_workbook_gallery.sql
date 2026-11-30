ALTER TABLE bundle_schema_revisions ADD COLUMN has_gallery INTEGER NOT NULL DEFAULT 0 CHECK (has_gallery IN (0, 1));
ALTER TABLE ticket_bundle_pins ADD COLUMN has_gallery INTEGER NOT NULL DEFAULT 0 CHECK (has_gallery IN (0, 1));

CREATE TABLE ticket_gallery_images (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL REFERENCES ticket_bundle_pins(ticket_id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    caption TEXT NOT NULL,
    filer_agent TEXT NOT NULL,
    filer_provider TEXT NOT NULL,
    filer_session TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    png BLOB NOT NULL,
    UNIQUE (ticket_id, label)
);
