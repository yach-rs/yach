INSERT INTO received_review_submitted_notes (review_id, id, unit, anchor_kind, stage, patch_index, section_index, side, line, body, author, created_at)
SELECT ?1, id, unit, anchor_kind, stage, patch_index, section_index, side, line, body, author, created_at
FROM received_review_draft_notes WHERE collective_domain_id = ?2 AND change_id = ?3 AND committed_height = ?4 AND artifact_digest = ?5;
