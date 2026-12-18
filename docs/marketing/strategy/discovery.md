---
title: Audience Discovery Brainstorm
description: Union of the two discovery brainstorms. Places both lists named come first. Not a checked inventory.
type: concept
status: brainstorm
updated: 2026-12-14
references:
  - docs/marketing/strategy/strategy.md
  - docs/marketing/campaigns/awesome-lists.md
  - docs/engineering/guides/install-yach.md
  - docs/engineering/guides/packaging-coverage.md
---

# How this audience finds new software

Union of the two brainstorms for the audience in [strategy.md](strategy.md): OSS maintainers, solo and founder engineers, and senior ICs on teams of about ten or fewer, with local tool autonomy. They already run parallel agent sessions and repo rules. The bottleneck is verification and diff quality.

Nothing here was checked the way [awesome-lists.md](../campaigns/awesome-lists.md) was. Names can be stale or noisier than they look. Places both brainstorms named are first. Everything only one brainstorm named follows, so the tent stays large.

## Named in both

### Aggregators and the essay that stands alone

- **Hacker News.** Show HN framed as the layer above a harness they already have, and the comments under someone else's post. Recurring threads such as "Ask HN: How are you actually using coding agents?"
- **Lobsters.** Denser with Rust, Nix, `jj`, and maintainers. Architectural depth travels further here than a launch.
- **Problem-first essays** that can carry either front page without being a launch: agents that ignore the build command, agents that touch the working checkout, what archived runs show about tokens, a gate that stopped a bad plan.

### Threads where the pain is already the topic

- **Reddit.** Answering real "how do you run several Claude Code or Codex sessions?" and "what is your worktree setup?" posts. Shared subreddits: `r/ClaudeAI`, `r/ExperiencedDevs`, `r/rust`, `r/NixOS`, `r/neovim`, `r/LocalLLaMA`.
- **X, Bluesky, and Mastodon.** Replies under complaints about tmux chaos, a rogue build, or a huge diff, with a short screen recording of one moment (checkout untouched, a gate stopping a plan, a build that is visibly stuck).
- **GitHub issues and discussions** on the harnesses and on worktree or loop tools, where someone has already hit a multi-session or verification limit.

### Shelves they browse on purpose

- **Awesome lists,** in the order in [awesome-lists.md](../campaigns/awesome-lists.md). Harness and orchestrator lists first, then protocol lists, then stack and local-first lists.
- **Harness and protocol directories.** ACP client listings, showcases for any ACP harness (for example, OpenCode, Goose and Claude Code), MCP client registries.
- **Package search.** `nixpkgs` and search.nixos.org, Homebrew cask, the AUR, `winget`, Flathub. Nix and Linux people do find tools by searching the catalog.
- **GitHub Trending and Explore,** for a day, when a harness or an orchestrator is moving. They still read the README and the issues before they install.

### Search

- Queries they type while stuck: parallel Claude Code or Codex sessions, a worktree per agent, keeping the checkout clean, forcing the project's build command, `jj` with coding agents, a token that must stay out of the session, a huge diff, the agent declaring done.
- **Comparison pages** a search or a chat answer can land on: against tmux plus worktrees, against an unattended Ralph or `/goal` loop, against an IDE-embedded agent, against other multi-session orchestrators.
- **Answers from Claude, ChatGPT, Perplexity, and Gemini.** Those answers repeat whatever the docs, the lists, and the threads already say. A chatbot is a waypoint into those, not a separate decision.

### Publications, audio, and video

- **Newsletters both lists named:** Console.dev, This Week in Rust, Changelog News, TLDR Dev, Pragmatic Engineer tooling roundups, Latent Space, Simon Willison, NixOS Weekly.
- **Podcasts both lists named:** Changelog (including Ship It), Latent Space, Rustacean Station. The episode that works is the engineering story, not a product tour.
- **Practitioner video.** Systems, Rust, Neovim, Nix, and coding-agent builders demoing a real workflow or a co-build. A 30–60 second silent clip of one concrete moment, for the feeds and for the README.

### Rooms

- **Harness chats.** Look for communities around any ACP harness. Examples include OpenCode Discord, Claude Code and Anthropic developer Discords, Codex and OpenAI developer forums, and Goose Discord.
- **Stack chats:** Zed and GPUI, Rust Discord and Zulip, Jujutsu Discord, NixOS Discourse and Matrix.
- **A person they already trust.** A teammate drops a link in Slack, a PR comment, a retro, or a 1:1. A screen share where someone asks what the app is. Dotfiles and `/uses` pages. One engineer on a small team adopts it alone, and others install because the diffs got cleaner.

### Talks

- Lightning talks and local meetups: Rust, Nix, systems, local-first, AI engineering.
- RustConf, NixCon, and AI Engineer. A live ticket on a real repo beats a slide deck.

## Only one brainstorm named them

Still in the tent. Grouped so the extra names stay findable.

### Also inside the harness

- Changelogs and in-product "what's new" for Claude Code, Codex, OpenCode, Goose, Pi, Gemini CLI, and Antigravity. A harness shipping its own loop or stop hook teaches the category.
- Docs sidebars for subagents, skills, hooks, permissions, worktrees, and plan mode.
- Vendor plugin and skill indexes, including the Claude Code Ralph plugin. Named MCP shelves: `modelcontextprotocol/servers`, Smithery, Glama, mcp.so.
- Vendor blogs and cookbooks: Anthropic engineering, the OpenAI cookbook, SST and OpenCode posts, Goose recipes.
- ACP working-group channels.

### Also next to the pain

- Geoffrey Huntley's writing and talks, `awesome-ralph`, `ralph-orchestrator`, the Cursor Ralph ports, and the Anthropic Ralph plugin page.
- `claude-squad` and its forks, Zellij layouts, container or sandbox wrappers, Steve Klabnik and the `jj` repo itself.
- Failure-titled posts beyond the ones above: a 400k-line diff, credentials left in the session, repo rules forgotten after a few runs.
- Terminal-agent roundups where the comments argue permissions. Thoughtworks Technology Radar once a technique they already use is a blip.
- Comparison targets named in one pass: Conductor, Vibe Kanban, Superset, Windsurf, and Zed as an IDE-embedded agent. Problem queries named in one pass: offloading a Rust build to another machine.

### Also publications and video

- Pointer.io, Software Lead Weekly, StaffEng essays whose ask is not a platform purchase.
- The Register when a technique becomes a feature. whatsnew.fyi's developer-tools feed and DevHunt Daily, when the item is a repo.
- Podcasts: Oxide and Friends, CoRecursive, devtools.fm, and a Software Engineering Daily episode that walks a repo.
- ThePrimeagen and peers, Zed and Helix streams, harness authors. Talks uploaded from AI DevCon, FOSDEM, EuroRust, RustNL, and Local-First Conf. An uncut "fix a real issue" recording.
- YouTube Shorts as a cut of the same 30–60 second clip.

### Also rooms and subreddits

- Reddit: `r/ClaudeCode`, `r/codex`, `r/opencode`, `r/tmux`, `r/claudecode`, `r/ChatGPTCoding`, `r/commandline`, `r/HelixEditor`, `r/git`, `r/github`.
- Mastodon instances: fosstodon.org and hachyderm.io.
- Iroh and n0 Discord, Local-First Software Discord, Helix's chat.
- Rands and other staff-plus groups. Technical founder circles when the post is a repo and a diff, including YC. A city meetup's leftover group chat.
- LWN, oss-security, and the maintainer Discords of libraries they are responsible for. The Git Contributor Summit and the small BoF, not the keynote.

### Also shelves and install paths

- GitHub topics (`acp`, `claude-code`, `codex`, `opencode`, `jj`, `gpui`, `rust`, `local-first`) and a README that loads fast.
- `llm-agents.nix`, NUR, Repology, the Snap Store, Chocolatey.
- A one-line install copied from a gist or a harness README. Source builds, for people who will not wait for a cask.
- GitHub code search for other people's `AGENTS.md`, skills, and hooks. Kagi, DuckDuckGo, and a docs-scoped search on the harness site.
- Release mail they already get: crates.io, This Week in Rust's crate list. "Used by" graphs and a peer README that grew one install line. Forge changelogs only when they change review.

### Also their own repo, and upstream

- The `yach-rs/yach` history itself. Senior engineers audit a devtool's repo before they install it. Public changelogs in the Ghostty, Zed, and Biome style, once a capability is real.
- Upstream fixes and issues on `gpui`, `jj`, `iroh`, ACP, OpenCode, and the Claude and Codex ACP adapters. A contributor profile is a backlink.
- Small extracted notes or crates from internals that pull a Rust or systems engineer back.
- Stack teams that highlight real apps: n0, Zed, ACP, OpenCode, Turso, Cachix, and `jj`.
- A committed `.config/yach.toml` sitting in a tree the way `flake.nix` or `mise.toml` does, so a passerby looks the name up. The distribution plan retired requiring a Yach file in someone else's `CONTRIBUTING.md`. This stays a discovery idea, not a prong.

## Easy to mistake for this audience

Busy, and they are the agreed not-audience. Listed so they are not treated as hits.

- Product Hunt, G2, Capterra, and analyst notes.
- Lovable, Replit, v0, Base44, Bolt, and other prompt-to-app launches.
- `r/nocode`, `r/SideProject` growth posts, Indie Hackers product launches, TikTok and Instagram tool demos, and "top 10 AI coding tools" pages.
- Cursor and Copilot autocomplete chatter that never leaves the editor tab.
- Vendor breakfasts, GitHub Universe keynotes, and newsletters whose reader cannot install without a ticket.
