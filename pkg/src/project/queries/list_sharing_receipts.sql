SELECT i.collective_domain_id,
       i.invitation_id,
       i.target_user_id,
       i.response_state,
       i.decision_bytes,
       s.notice_revision,
       s.phase,
       s.signed_bytes
FROM project_sharing_invitations AS i
JOIN project_sharing_notice_submissions AS s
  ON s.collective_domain_id = i.collective_domain_id
 AND s.invitation_id = i.invitation_id
 AND s.target_user_id = i.target_user_id
 AND s.notice_revision = (
     SELECT MAX(latest.notice_revision)
     FROM project_sharing_notice_submissions AS latest
     WHERE latest.collective_domain_id = i.collective_domain_id
       AND latest.invitation_id = i.invitation_id
       AND latest.target_user_id = i.target_user_id
 )
ORDER BY i.collective_domain_id, i.invitation_id, i.target_user_id;
