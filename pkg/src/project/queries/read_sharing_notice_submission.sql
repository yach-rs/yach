SELECT personal_domain_id, signed_bytes, event_id, phase
FROM project_sharing_notice_submissions
WHERE collective_domain_id = ? AND invitation_id = ? AND target_user_id = ? AND notice_revision = ?;
