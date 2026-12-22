SELECT unit, anchor_kind, stage, patch_index, section_index, side, line, body, author, created_at
FROM received_review_draft_notes WHERE collective_domain_id = ?1 AND change_id = ?2 AND committed_height = ?3 AND artifact_digest = ?4 ORDER BY created_at, id;
