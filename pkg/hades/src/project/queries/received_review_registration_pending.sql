SELECT registration_id FROM received_review_registrations
WHERE state != 'committed' AND outcome IS NOT 'rejected' AND outcome IS NOT 'signing-refused'
ORDER BY registration_id;
