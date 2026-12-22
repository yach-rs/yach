INSERT INTO ticket_file_review_submitted_notes
    (review_id, id, path, source_path, anchor_kind, section, side, line, old_commit, new_commit, body, author, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13);
