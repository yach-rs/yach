INSERT INTO received_review_draft_acceptances (collective_domain_id, change_id, path, accepted_commit, author, accepted_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT (collective_domain_id, change_id, path, accepted_commit) DO UPDATE SET author = excluded.author, accepted_at = excluded.accepted_at;
