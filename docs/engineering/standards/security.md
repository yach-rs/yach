---
title: Security Standards
description: Yach's rules for private data, credentials, untrusted input, filesystem scope, sensitive operations, and runtime execution boundaries.
type: standard
updated: 2026-10-30
references:
  - AGENTS.md
---

Yach owns its security boundaries. Sluice wallet, venue, and trading-account contracts are not Yach requirements.

## Private data and credentials

- Treat documents, prompts, credentials, and session data as private. Do not log their contents or include them in diagnostics by default.
- Never commit secrets, credential payloads, or personal runtime data.
- Redact secret-bearing debug output and error details. Keep credentials out of public metadata and transport responses.
- Use existing credential-storage mechanisms when needed; do not invent plaintext credential persistence.
- Keep configuration, storage paths, and credential namespaces distinct from sibling applications.

## Input and execution

- Validate untrusted input at its boundary. Treat document content and agent/tool output as data, not trusted instructions or executable code.
- Constrain filesystem operations to authorized scope. Validate names and paths before operations based on user/provider input.
- Authorize sensitive operations at the actual execution boundary, not only in presentation code.
- Keep provider and external-tool permissions least-privileged. Do not send private content externally without intended authorization.
- Use the owning runtime's sandbox and resource controls for untrusted execution. Do not bypass them with application-local process execution.
- Verify actual transport and storage design before documenting framework-specific security guarantees.
