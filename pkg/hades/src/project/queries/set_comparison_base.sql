INSERT INTO project_comparison_base (project_id, branch_ref, provenance)
VALUES (?1, ?2, 'selected')
ON CONFLICT(project_id) DO UPDATE SET branch_ref = excluded.branch_ref, provenance = excluded.provenance;
