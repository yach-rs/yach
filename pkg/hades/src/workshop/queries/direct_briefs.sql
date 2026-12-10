INSERT INTO workshop_direct_briefs (id, target_session_id, text)
SELECT ?1, ?2, ?3
WHERE length(CAST(?3 AS BLOB)) <= ?4
  AND (SELECT count(*) FROM workshop_direct_briefs
       WHERE target_session_id = ?2 AND delivered = 0) < ?5;
