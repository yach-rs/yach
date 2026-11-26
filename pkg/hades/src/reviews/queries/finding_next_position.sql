SELECT COALESCE(MAX(position) + 1, 0) FROM findings WHERE review_id = ?1
