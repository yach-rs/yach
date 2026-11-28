UPDATE findings
SET title = COALESCE(?2, title),
    expected = COALESCE(?3, expected),
    actual = COALESCE(?4, actual),
    impact = COALESCE(?5, impact),
    risk = COALESCE(?6, risk),
    evidence = COALESCE(?7, evidence),
    revision_marker = ?8,
    fields_json = COALESCE(?9, fields_json),
    tasks_json = COALESCE(?10, tasks_json)
WHERE id = ?1;
