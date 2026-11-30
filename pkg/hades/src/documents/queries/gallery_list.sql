SELECT id, label, caption, filer_agent, filer_provider, stage_number, created_at
FROM ticket_gallery_images WHERE ticket_id = ?1 ORDER BY created_at, id;
