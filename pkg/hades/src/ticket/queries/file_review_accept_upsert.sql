INSERT INTO ticket_file_review_draft_acceptances (ticket_id, path, source_path, accepted_commit, reviewer, accepted_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT (ticket_id, path, accepted_commit) DO UPDATE SET source_path = excluded.source_path,
    accepted_commit = excluded.accepted_commit, reviewer = excluded.reviewer, accepted_at = excluded.accepted_at;
