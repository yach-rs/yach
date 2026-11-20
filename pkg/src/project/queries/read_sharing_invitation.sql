SELECT owner_peer_id, source_proof, invitation_bytes, decision_bytes,
       bootstrap_descriptor, genesis_fingerprint, expected_snapshot_hash,
       response_revision, response_state
FROM project_sharing_invitations
WHERE collective_domain_id = ? AND invitation_id = ? AND target_user_id = ?;
