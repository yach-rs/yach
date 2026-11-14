CREATE TABLE job_record_recipients (
    execution_id TEXT NOT NULL,
    controller TEXT NOT NULL,
    descriptor_json TEXT NOT NULL,
    envelope_json TEXT NOT NULL,
    PRIMARY KEY (execution_id, controller)
);
