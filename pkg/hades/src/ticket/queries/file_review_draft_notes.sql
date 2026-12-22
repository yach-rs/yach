SELECT id, path, source_path, anchor_kind, section, side, line, old_commit, new_commit, body, author, created_at
FROM ticket_file_review_draft_notes WHERE ticket_id = ?1 ORDER BY created_at, id;
