---
title: 1008 Decide domain
description: Designed provider-neutral decision nodes that ask bounded typed questions, use separate model credentials, and record their answers.
roadmap_row: oh-yeah
depends_on: [1002, 1003]
type: guide
updated: 2026-11-12
references:
  - PRODUCT.md
  - docs/product/zarchives/early-iterations/orchestration.md
  - docs/external/jev/jev-api.md
---

**Status:** Designed (user, 2026-11-12): a backend domain with no screens, so it has nothing to draw; product and design are happy with it, engineering hasn't signed off. Not implemented. It builds before 1010 Workshop, whose researchers use decision nodes.

**Roadmap row:** Oh yeah (scoped — the Oh yeah row's Sonya nudges and Workshop intents need a reusable decision node; until it lands, Sonya's Aha nudges use her ordinary session judgement).

**Owner:** Corv (a new reusable home, a crate beside Corv or Corv growing a second domain so that today's Corv becomes Corv Discuss beside Corv Decide).

## Purpose

A decision node asks a decision model one bounded question with typed answers and returns the answer for the flow to act on. It is not an ACP session — no workspace, no harness, no tools beyond the question's context. Decide defines a Jev-shaped typed-question API as provider-neutral traits, with its own API keys separate from harness subscriptions, so decisions never compete with coding sessions for a subscription's limits. Every decision is recorded in the ticket's record. This PRD builds that domain, scoped to Oh yeah.

## Requirements

1. **A decision node asks a decision model one bounded question with typed answers** — and returns the answer for the flow to act on; it is not an ACP session: no workspace, no harness, no tools beyond the question's context ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
2. **Question types follow Jev's API:** yes/no (a probability), choice (one of a fixed set of options), score (one of a few ordered levels), and box (a region in an image); each answered with typed values and a confidence ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md); [Jev API reference](../../../../external/jev/jev-api.md)).
3. **The Decide domain defines the Jev-shaped model as provider-neutral traits** — each provider is a trait implementation that connects its own API to it (most map closely, for example through structured outputs), keeping provider-specific logic out of the domain core ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
4. **Decision models use their own API keys, separate from harness subscriptions** — so decisions never compete with coding sessions for a subscription's limits; for that reason Decide is always a separate domain from Discuss, even if it sits inside the Corv crate ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
5. **Decision nodes live inside flows** — the ticket graph itself stays a straight line of pairs ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
6. **Every decision is recorded** — question, options, answer, confidence, model — in the ticket's record; replay reads the recorded answer rather than asking again ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
7. **Until Decide lands, Sonya's Aha nudges use her ordinary session judgement** — not decision nodes ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md); 1003 Onboarding sequences).

## Out of scope

- Per-provider limits — open.

## Decided at implementation

- Crate placement (a crate beside Corv or Corv Decide inside the Corv crate).
- How decisions are encoded in the ticket's record.
- The provider trait's exact shape.

## Open questions

- Crate placement ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
- Per-provider limits ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
- How decisions are recorded in the ticket's record ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
- Determinism and replay ([ORCH-05d](../../../zarchives/early-iterations/orchestration.md)).
