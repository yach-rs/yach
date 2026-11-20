UPDATE workshop_links SET journal_step = 'anchor_written', journal_json = ?2 WHERE id = ?1 AND pending_revision = ?3;
