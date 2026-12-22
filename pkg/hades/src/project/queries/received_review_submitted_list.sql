SELECT id, committed_height, artifact_digest, reviewer, submitted_at, verdict, summary, head_commit, changed_count, accepted_count, remaining_count
FROM received_reviews WHERE collective_domain_id = ?1 AND change_id = ?2 ORDER BY submitted_at, id;
