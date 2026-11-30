SELECT branch, commit_oid, overridden FROM ticket_takeoff_records
WHERE ticket_id = ?1 AND stage_number = ?2;
