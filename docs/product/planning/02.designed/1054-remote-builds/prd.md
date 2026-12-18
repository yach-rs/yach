---
title: 1054 Remote Builds
references: []
roadmap_row: null
description: Run builds on user-authorized remote machines.
depends_on: []
---
## To be done

* Run builds on remote machines, so a server can supply build capacity without needing to run an interactive harness session or manage harness authentication there.
* Let the user choose a default machine for a build. The user or an agent can override that choice for an individual run; the override does not change the build's default.
* Let the user decide which remote machines agents may use in each project. An agent can request a build on machine X when X is available to it for that project.
* Support remote builds from agent workspaces. Support from user workspaces is not required.
* Send the whole current workspace over iroh to the selected machine, prepare it there, and run the relevant build or script node. Consider a tarball or jj for the transfer; the mechanism is not yet decided. The build needs the actual workspace being worked on, not merely a fresh checkout of its starting commit.
* Keep the existing mechanisms for placing and moving sessions between machines; this work adds remote build execution, not a redesign of session placement.

## Open

* How are build results, logs and any resulting files returned or made available?
* What should happen if the selected machine is unavailable or the transfer or build fails?
* How should workspace contents and transfer boundaries be handled, including uncommitted and generated files?
