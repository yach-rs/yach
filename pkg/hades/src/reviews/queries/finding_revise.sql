UPDATE findings
SET title = COALESCE(?2, title),
    expected = COALESCE(?3, expected),
    actual = COALESCE(?4, actual),
    impact = COALESCE(?5, impact),
    risk = COALESCE(?6, risk),
    evidence = COALESCE(?7, evidence),
    revision_marker = ?8
WHERE id = ?1;
