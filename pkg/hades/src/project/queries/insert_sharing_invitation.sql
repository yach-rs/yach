INSERT INTO project_sharing_invitations (
    collective_domain_id, invitation_id, target_user_id, owner_peer_id,
    source_proof, invitation_bytes, bootstrap_descriptor,
    genesis_fingerprint, expected_snapshot_hash
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (collective_domain_id, invitation_id, target_user_id) DO NOTHING;
