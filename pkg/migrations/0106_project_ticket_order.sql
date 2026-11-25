CREATE TABLE project_ticket_order (
    project_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (project_id, ticket_id)
);

CREATE INDEX project_ticket_order_position ON project_ticket_order(project_id, position);

-- One order per project: Needs you's saved positions first, then In flight's.
INSERT OR IGNORE INTO project_ticket_order (project_id, ticket_id, position)
SELECT project_id, ticket_id, position + CASE group_key WHEN 'needs_you' THEN 0 ELSE 1000000 END
FROM ticket_arrangements;

DROP TABLE ticket_arrangements;
