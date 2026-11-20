INSERT INTO project_sharing_notice_submissions (
    collective_domain_id, invitation_id, target_user_id, notice_revision,
    personal_domain_id, signed_bytes, event_id, phase
) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (collective_domain_id, invitation_id, target_user_id, notice_revision) DO NOTHING;
