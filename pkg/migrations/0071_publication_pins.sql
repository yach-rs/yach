ALTER TABLE tickets ADD COLUMN publication_pin_json TEXT;
ALTER TABLE publishing_operations ADD COLUMN workshop_pin_json TEXT;
ALTER TABLE publishing_operations ADD COLUMN workshop_pin_matched INTEGER;
