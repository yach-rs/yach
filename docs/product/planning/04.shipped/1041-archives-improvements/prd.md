---
title: 1041 Improve Archives
description: Archive ticket data in Parquet and remove its live copies.
updated: 2026-12-01
references:
  - pkg/hades/src/ticket/archive.rs
  - pkg/hades/src/ticket/queries/archive_capture_sessions.sql
  - pkg/migrations/0089_ticket_archives.sql
---

## Output

The output of the work is a single parquet file that can be logged on the personal chain, and shared/logged using the project chain + iroh blobs/docs mechanics. The single parquet file should be a zipped file (or tarballs as long as those can work on windows) with zstd or other compression added to iroh and gossipable within the zone of sharing. 

## North Star

There are two interrelated purposes of the archive function.

1. To be able to have a single compressed artifact to share and that collaborators can "load" thatt artifact into their yach's and see what the user's agents did and why. 
2. To be able to have a single compressed artifact over the entirety of the work ticket so that the user can have a full view from concept to delivery and documentation of the work as a basis for future RL refinement of LLM models. Note that we are not building the RL system, simply archiving the data in a structured manner so that latter it can be used as such. 

## Ideas

- Archive ticket-owned chats from every supported provider in the ticket's Parquet file.
- Include messages, tool activity, questions and permissions, attachments, session metadata, and child and recovery chats.
- Use provider history. Don't mark incomplete history nor verify the archive opens offline.
- Remove archived session rows, cached turns, subagent tracking, and session-scoped settings and bindings from `discuss.db`.
- Remove obsolete session links and launch, join, retry, and recovery bookkeeping from `yach.db`. Keep a small archive index and leave shared chats alone.
- Move usage and cost rows only once reports can read them from archives.
- Include ticket workbooks (document versions and gallery images), tasks, reviews, and finished build records with stdout/stderr in the same Parquet file. Remove their ticket-owned rows from `yach.db` and the archived build logs from disk. Keep reusable schemas, lists, and shared workbooks live.
- When a phase has jj task commits, include a Git patch series in the ticket’s Parquet file: one patch per jj task commit, in order, with author and commit message preserved. Export from the phase base through the last jj task commit, not from the squashed Git landing commit, so the series can be replayed with `git am`.
- Include per-phase Git provenance: takeoff branch and commit where recorded, whether the branch was overridden, any landing destination override, and the merge-back destination, outcome, and returned commit.
- Include publication receipts: what was pushed or shared, where it went, and the outcome. Exclude credentials and live sharing grants.
- Include the final ticket state and field values, phase shape revision history, and reopen history, even for tickets with no execution Parquet record.
- Exclude gate decision evidence, execution timelines, and which machine ran a delegated phase.
