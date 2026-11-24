INSERT INTO workshop_launch_uses
    (id, adoption_id, work_item_id, revision, project_id, target_json, launch_type, owner_evidence_json, recorded_at)
VALUES (?1, ?1, ?1, 0, ?2, ?3, ?4, '{"kind":"trial"}', unixepoch());
