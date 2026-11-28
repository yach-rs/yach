ALTER TABLE reviews ADD COLUMN stage_number INTEGER CHECK (stage_number > 0);
