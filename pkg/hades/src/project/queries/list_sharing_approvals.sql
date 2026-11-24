SELECT owner_peer_id, collective_domain_id, invitation_id, target_user_id, decision_bytes
FROM project_sharing_invitations
WHERE decision_bytes IS NOT NULL
ORDER BY collective_domain_id, invitation_id, target_user_id;
