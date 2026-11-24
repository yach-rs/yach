INSERT OR IGNORE INTO project_gap_dismissals
    (project_id, kind, target, fingerprint, dismissed_at)
VALUES (?1, ?2, ?3, ?4, ?5);
