INSERT INTO received_review_draft_notes
    (id, collective_domain_id, change_id, committed_height, artifact_digest, unit, anchor_kind, stage, patch_index, section_index, side, line, body, author, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15);
