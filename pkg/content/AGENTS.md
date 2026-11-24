# Yach Application Content

This is Yach's application-content area, not reusable Corv runtime implementation.

## Ownership

- `agents/`, `skills/`, and `commands/` hold application content.
- `fonts/`, `logos/`, and `themes/` hold shared assets. Brand assets are symlinks to their masters in `docs/design/`; edit the masters.
- Copied trading personas, research methods, and Sluice identifiers are migration material, not an approved Yach catalog.
- Do not rename, remove, or rewrite content incidentally during documentation cleanup. A Yach catalog and its registration need explicit scope.
- Corv owns reusable definition types, provider formats, materialization, and runtime behavior in the sibling Aves repository. Consult its rules and current source.
- Do not embed Yach content into Corv or import Sluice's catalog as a default.

## Changes and verification

- Verify Yach's actual registry and consumer before documenting registration paths, required IDs, versions, or Team membership. Do not invent an unimplemented registry.
- Preserve meaningful stable identities and supporting bundle files when changing a registered catalog; follow the actual consumer's versioning contract.
- Keep content instructions separate from runtime orchestration and API implementation.
- Test reusable consumers with small isolated catalogs, not application content.
- Yach currently injects an empty `AssetLibrary` from `pkg/hades/src/app.rs`; copied content is not registered.
- Follow [root rules](../../AGENTS.md). Do not prescribe sibling-application test commands for Yach.
