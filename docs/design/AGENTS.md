---
title: Design agent rules
---

# Design – agent rules

This folder holds Yach's design work of every kind: brand, product, marketing and anything added later. [DESIGN.md](../../DESIGN.md) is the design authority. 

Follow [root rules](../../AGENTS.md). The root [product rules](../../PRODUCT.md) rule the product domain.

## Phases and disciplines

Each phase holds one folder per design discipline, such as `brand/` and `product/`. Add a discipline folder, such as `marketing/`, when work of that kind first appears.

- **`01.designing/` — in flight by design team.** Shared work that isn't approved. Stash freely; delete what a later decision supersedes. Nothing here is a design decision or an anchor, and it is never cited as approved.
- **`02.agreed/` — handed off to discipline, not yet built.** Agreed work waiting to be built. When a later decision makes it stale, fix it or note what changed.
- **`03.shipped/` — built, in use.** What ships today, plus the brand that ships. The inherited shell and settings carry no comps here; their decisions are written in their design docs, and the running UI is the reference.

Work moves forward one phase at a time. When something ships, prefer real screenshots or production files over generated comps. Delete losing options once a round settles.

## Brand design

- The `brand/` folders ahold the master copy of every brand asset, and brand work commonly sits in any of the three phases. Anything elsewhere that needs a brand asset, such as the build under `pkg/`, symlinks to the master; never keep a second real copy, and edit the master, not the link.
- Fonts and themes are build assets, not brand assets, and stay in `pkg/`.

## Product design

- `product/` here mostly holds work in design that isn't a PRD yet and shipped designs. 
- Product design that belongs to a PRD lives in that PRD's folder, comps and spec together; don't split a PRD. Design assets move into the PRD as soon as the PRD exists
- Shipped comps move to `03.shipped/product/` when they are built. 
- `02.agreed/product/` there's very little reason for it to be populated..

How comps are generated, anchored, checked and landed is in the `product-design` and `impeccable` skills, not here.
