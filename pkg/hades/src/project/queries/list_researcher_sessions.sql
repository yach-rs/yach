SELECT s.purpose, s.session_id, s.provider
FROM project_sonya_sessions s
JOIN workshop_researchers r ON r.project_id = s.project_id
WHERE r.room = CASE s.purpose
    WHEN 'researcher-phases' THEN 'stages'
    WHEN 'researcher-context' THEN 'context'
    WHEN 'researcher-machines' THEN 'terrain'
END;
