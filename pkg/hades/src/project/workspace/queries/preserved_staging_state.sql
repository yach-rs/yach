SELECT EXISTS(SELECT 1 FROM preserved_source_purged WHERE ticket_id = ?1);
