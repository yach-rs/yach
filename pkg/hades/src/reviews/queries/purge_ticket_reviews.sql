DELETE FROM review_adopted_tasks WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM review_adopted_findings WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM review_verifications WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM decisions WHERE finding_id IN (SELECT f.id FROM findings f JOIN reviews r ON r.id = f.review_id WHERE r.ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM review_tasks WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM review_workbooks WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM review_parents WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM findings WHERE review_id IN (SELECT id FROM reviews WHERE ticket_id = ?1) AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM reviews WHERE ticket_id = ?1 AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
