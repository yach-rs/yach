SELECT 1 FROM reviews child JOIN reviews parent ON parent.id = child.child_of
WHERE (child.ticket_id = ?1 AND parent.ticket_id != ?1) OR (child.ticket_id != ?1 AND parent.ticket_id = ?1)
UNION ALL
SELECT 1 FROM review_parents p JOIN reviews a ON a.id = p.review_id JOIN reviews b ON b.id = p.parent_review_id
WHERE (a.ticket_id = ?1 AND b.ticket_id != ?1) OR (a.ticket_id != ?1 AND b.ticket_id = ?1)
UNION ALL
SELECT 1 FROM review_adopted_findings x JOIN reviews a ON a.id = x.review_id JOIN findings f ON f.id = x.finding_id JOIN reviews b ON b.id = f.review_id
WHERE (a.ticket_id = ?1 AND b.ticket_id != ?1) OR (a.ticket_id != ?1 AND b.ticket_id = ?1)
UNION ALL
SELECT 1 FROM review_verifications x JOIN reviews a ON a.id = x.review_id JOIN findings f ON f.id = x.finding_id JOIN reviews b ON b.id = f.review_id
WHERE (a.ticket_id = ?1 AND b.ticket_id != ?1) OR (a.ticket_id != ?1 AND b.ticket_id = ?1)
UNION ALL
SELECT 1 FROM review_adopted_tasks x JOIN reviews a ON a.id = x.review_id JOIN findings f ON f.id = x.source_finding_id JOIN reviews b ON b.id = f.review_id
WHERE (a.ticket_id = ?1 AND b.ticket_id != ?1) OR (a.ticket_id != ?1 AND b.ticket_id = ?1)
UNION ALL
SELECT 1 FROM review_adopted_tasks x JOIN reviews a ON a.id = x.review_id JOIN findings f ON f.id = x.target_finding_id JOIN reviews b ON b.id = f.review_id
WHERE (a.ticket_id = ?1 AND b.ticket_id != ?1) OR (a.ticket_id != ?1 AND b.ticket_id = ?1)
LIMIT 1
