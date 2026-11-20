SELECT personal_domain_id, signed_bytes, event_id
FROM project_sharing_notice_submissions
WHERE phase != 'committed'
ORDER BY collective_domain_id, invitation_id, target_user_id, notice_revision;
