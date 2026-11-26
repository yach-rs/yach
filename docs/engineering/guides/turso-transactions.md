---
title: Turso Transactions
description: 'How Hades code begins, uses and commits Turso transactions: deferred or immediate behavior, rollback on drop, affected-row checks, and the pinned API''s limits.'
type: guide
updated: 2026-11-26
references:
- Cargo.toml
- AGENTS.md
- pkg/hades/src/documents/filing.rs
- pkg/hades/src/utils/database.rs
- pkg/hades/src/tasks/AGENTS.md
---
# Turso Transactions

How Hades code runs multi-statement database work. The API facts below were checked against the pinned `turso` 0.8.4 source (`Cargo.toml`); the usage rules are the ones Hades code already follows. Database ownership, the connection cache and migrations are in [application database](../architecture/application-database.md).

## The shape

`pkg/hades/src/documents/filing.rs` is the model for a checked write:

```rust
let database = open_local_db(&self.config_dir).await?;
let mut connection = connect_database(&database).await?;
let tx = connection
    .transaction_with_behavior(TransactionBehavior::Immediate)
    .await?;
let mut rows = tx.query(SLOT, (ticket, kind.as_str())).await?;
let row = rows.next().await?.ok_or(DocumentsError::UnknownSlot)?;
drop(rows);
// ...checks return typed errors with `?`; the transaction rolls back...
tx.execute(INSERT, turso::params![/* ... */]).await?;
tx.commit().await?;
```

1. Open the shared database with `open_local_db` and connect with Aves's `connect_database`. Do not construct a database handle another way.
2. Begin the transaction on a `mut` connection.
3. Run every read and write through `tx`; it derefs to `Connection`, so `query`, `execute` and `prepare` are available on it.
4. Drop a `Rows` cursor before the next statement.
5. Call `tx.commit().await?` last. It consumes the transaction.

## Choosing the behavior

| Call | Begins | Use |
|---|---|---|
| `connection.transaction()` | `DEFERRED` | Grouped writes with no check that depends on an earlier read |
| `connection.transaction_with_behavior(TransactionBehavior::Immediate)` | `IMMEDIATE`, write lock taken up front | Read-check-then-write: version checks, uniqueness checks, compare-and-set |

Both are in use across Hades. Use `Immediate` whenever a write depends on a value read inside the same transaction, as `filing.rs` does for `expected_version` and the non-repeating slot count. `Exclusive` and `Concurrent` exist in the enum and are not used.

## API facts (turso 0.8.4)

- `transaction()` and `transaction_with_behavior()` take `&mut Connection`, so nesting is a compile error. `unchecked_transaction()` takes `&Connection` and is not used in Hades.
- `commit(self)`, `rollback(self)` and `finish(self)` consume the transaction.
- `DropBehavior` defaults to `Rollback`. `Drop` cannot run async SQL: it records the pending behavior on the connection, and the rollback is applied at that connection's next operation.
- `Connection::execute` returns `Result<u64>`, the number of rows changed.
- There are no savepoints. A rollback ends the transaction; open a new one to continue.
- `batch` commits statement by statement; `transactional_batch(stmts, behavior)` wraps the batch in one transaction and rejects `BEGIN`, `COMMIT`, `END`, `ROLLBACK`, `SAVEPOINT` and `RELEASE` statements.

## Rules

- **An early return is the rollback.** Return the typed error with `?`; do not call `rollback()` on each failure path. Forgetting `commit()` discards the work.
- **Check affected rows on conditional writes.** A compare-and-set `UPDATE ... WHERE version = ?` is confirmed by `execute(...) == 1`; anything else is a typed stale error (`VersionStale` in `filing.rs`).
- **SQL stays in `queries/*.sql`.** Bind each file to a module-level constant with `include_str!` and pass the constant; see the [root rules](../../../AGENTS.md).
- **Bind parameters, never format SQL.** Use a tuple for a few values and `turso::params![...]` for long lists.
- **Share a transaction by passing it.** A helper that must write inside another domain's transaction takes the caller's transaction and makes no bus calls, as the Tasks seam does for Ticket (`pkg/hades/src/tasks/AGENTS.md`).
- **Errors stay typed.** Database errors convert into the domain error through `From`; see [Error Handling](../standards/error-handling.md).

## Tests

Tests build the schema with `apply_all_migrations` on a temporary directory and open it with the same `open_local_db`, which uses single-process coordination under `cfg(test)`. See [Tests](../standards/tests.md).
