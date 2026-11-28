ALTER TABLE review_schemas ADD COLUMN allow_parent INTEGER NOT NULL DEFAULT 0 CHECK (allow_parent IN (0, 1));
ALTER TABLE reviews ADD COLUMN child_of TEXT REFERENCES reviews(id) ON DELETE CASCADE;
ALTER TABLE reviews ADD COLUMN deferred_at INTEGER;
CREATE INDEX reviews_child_of ON reviews(child_of);
