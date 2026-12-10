ALTER TABLE project_tasks ADD COLUMN event_selector TEXT
    CHECK ((event_selector IS NULL) OR (schedule = ''));
