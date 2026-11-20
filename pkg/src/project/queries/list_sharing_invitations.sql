SELECT collective_domain_id, invitation_id, target_user_id
FROM project_sharing_invitations
WHERE collective_domain_id = ?1
ORDER BY invitation_id, target_user_id;
