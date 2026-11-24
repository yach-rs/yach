INSERT INTO workshop_launch_uses
    (id, adoption_id, work_item_id, revision, project_id, target_json, launch_type, owner_evidence_json, recorded_at)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?11, ?7, ?8
WHERE EXISTS (
    SELECT 1 FROM ticket_stages s JOIN tickets t ON t.id = s.ticket_id
    WHERE s.ticket_id = ?9 AND s.stage_number = ?10 AND t.project_id = ?5
      AND t.state = '"active"' AND s.status = '"upcoming"' AND s.child_flow_id IS NULL
      AND NOT EXISTS (SELECT 1 FROM ticket_stage_launches l WHERE l.ticket_id = s.ticket_id AND l.stage_number = s.stage_number)
);
