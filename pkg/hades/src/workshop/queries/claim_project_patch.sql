UPDATE workshop_project_patches SET status = 'failed', reason = 'outcome_unknown' WHERE id = ?1 AND status = 'proposed';
