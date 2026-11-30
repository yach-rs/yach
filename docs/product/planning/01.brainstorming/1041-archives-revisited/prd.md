---
title: 1041 Revisit Archives
description: Archive ticket data in Parquet and remove its live copies.
updated: 2026-11-30
references:
  - pkg/hades/src/ticket/archive.rs
  - pkg/hades/src/ticket/queries/archive_capture_sessions.sql
  - pkg/migrations/0089_ticket_archives.sql
---

- Archive ticket-owned chats from every supported provider in the ticket's Parquet file.
- Include messages, tool activity, questions and permissions, attachments, session metadata, and child and recovery chats.
- Use provider history. Don't mark incomplete history nor verify the archive opens offline.
- Remove archived session rows, cached turns, subagent tracking, and session-scoped settings and bindings from `discuss.db`.
- Remove obsolete session links and launch, join, retry, and recovery bookkeeping from `yach.db`. Keep a small archive index and leave shared chats alone.
- Move usage and cost rows only once reports can read them from archives.
- Include ticket workbooks (document versions and gallery images), tasks, reviews, and finished build records with stdout/stderr in the same Parquet file. Remove their ticket-owned rows from `yach.db` and the archived build logs from disk. Keep reusable schemas, lists, and shared workbooks live.
