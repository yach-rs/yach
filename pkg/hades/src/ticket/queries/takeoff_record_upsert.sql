INSERT INTO ticket_takeoff_records (ticket_id, stage_number, branch, commit_oid, overridden)
VALUES (?1, ?2, ?3, ?4, ?5)
ON CONFLICT (ticket_id, stage_number) DO UPDATE SET
    branch = excluded.branch, commit_oid = excluded.commit_oid, overridden = excluded.overridden;
