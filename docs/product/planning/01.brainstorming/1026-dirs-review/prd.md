---
title: 1026 Review Dirs we Use
description: Separate config_dir from data_dir and cache_dir
roadmap_row: aha
depends_on: []
updated: 2026-11-20
references: []
---

## Idea

* currently we shove everything for yach into a "config_dir"
* the config_dir does so much more
* we should separate out the state that should be in .local/... as data_dir items; this should be the db's and the logs and the agent runtime dirs and the iroh stuff
* we should separate out the things we use caching for (custom agent files, icons, and the like); this should be in the cache_dir where it is actually cached content and/or in the config_dir if it's meant to be retained
* we should add a --data-dir flag to the yach CLI to allow the user to specify a different data_dir which is meaningful when we are working on QA items or mocking onboarding, etc.
* allow the user to set a config for the builds dir that is not where we go by default even after this split.
