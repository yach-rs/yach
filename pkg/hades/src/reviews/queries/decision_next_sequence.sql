SELECT COALESCE(MAX(sequence), 0) + 1 FROM decisions WHERE finding_id = ?1;
