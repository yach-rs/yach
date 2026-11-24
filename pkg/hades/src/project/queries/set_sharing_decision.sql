UPDATE project_sharing_invitations
SET decision_bytes = ?
WHERE collective_domain_id = ? AND invitation_id = ? AND target_user_id = ?
  AND (decision_bytes IS NULL OR decision_bytes = ?);
