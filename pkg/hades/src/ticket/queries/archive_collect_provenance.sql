SELECT s.stage_number, t.branch, t.commit_oid, t.overridden,
       a.destination_override, m.destination, m.state, m.returned_commit
FROM ticket_stages AS s
LEFT JOIN ticket_takeoff_records AS t
    ON t.ticket_id = s.ticket_id AND t.stage_number = s.stage_number
LEFT JOIN ticket_approval_records AS a
    ON a.ticket_id = s.ticket_id AND a.stage_number = s.stage_number
LEFT JOIN ticket_merge_back AS m
    ON m.ticket_id = s.ticket_id AND m.stage_number = s.stage_number
WHERE s.ticket_id = ?1
ORDER BY s.stage_number;
