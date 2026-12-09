UPDATE ticket_archive_changes
SET descriptor = ?2, blob_hash = ?3
WHERE change_id = ?1 AND state = 'none' AND descriptor IS NULL AND blob_hash IS NULL
  AND ticket_id = ?4 AND kind = ?5 AND content_digest = ?6 AND domain = ?7 AND format_version = ?8
