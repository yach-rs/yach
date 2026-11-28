INSERT INTO review_verifications (review_id, finding_id) VALUES (?1, ?2)
ON CONFLICT (review_id, finding_id) DO NOTHING;
