UPDATE project_sharing_invitations
SET response_revision = ?, response_state = ?
WHERE collective_domain_id = ? AND invitation_id = ? AND target_user_id = ?
  AND response_revision = ?;
