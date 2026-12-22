SELECT unit, anchor_kind, stage, patch_index, section_index, side, line, body, author, created_at
FROM received_review_submitted_notes WHERE review_id = ?1 ORDER BY created_at, id;
