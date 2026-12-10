SELECT session_id FROM sonya_scope_sessions
WHERE ?1 = 'application' AND scope_kind = 'application' AND project_id IS NULL AND ticket_id IS NULL
UNION ALL
SELECT s.session_id FROM project_sonya_sessions s
JOIN workshop_researchers r ON r.project_id = s.project_id
WHERE s.purpose = ?1 AND r.room = CASE ?1
    WHEN 'researcher-phases' THEN 'stages'
    WHEN 'researcher-context' THEN 'context'
    WHEN 'researcher-machines' THEN 'terrain'
END;
