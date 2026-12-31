---
status: approved
issue: 260
intent: intent/2026-12-31-260-sqlite-rmcp-update.md
---

# Spec: a fixed SQLite under the encrypted meeting database

## Design

- `Cargo.toml`: `rusqlite` 0.40.2 to 0.44.0, same features. It brings `libsqlite3-sys` 0.41.0, SQLCipher 4.21.0 and SQLite
  3.54.1. OpenSSL stays bundled as today.
- `Cargo.toml`: `rmcp` `=3.8.0` to `=3.9.0`, the first fixed version. `rmcp-macros` must be set to 3.9.0 in `Cargo.lock` as
  well: cargo picks 3.17.1 by itself, and that does not compile with `rmcp` 3.9.0.
- `src/daemon/session/library.rs:223`: `extended_code` is now a `NonZero`, so compare `extended_code.get()`.
- One new test in `src/db/encryption.rs`: the running library reports SQLite 3.54.0 or later. The audit cannot see this, because
  it judges `libsqlite3-sys` by its own number and not by the SQLite inside SQLCipher.
- `src/db/encryption.rs` and the schema do not change otherwise. SQLCipher stays at major version 4, with the same file format.

## Alternatives rejected

- **`rusqlite` 0.41:** the audit turns green, but its SQLCipher still holds SQLite 3.53.4, which has the fault.
- **`rusqlite` 0.42 or 0.43:** they have the fixed SQLite too, but not the later memory safety fixes in `rusqlite` itself. The
  code change needed for 0.44 is one line.
- **`rmcp` 3.17.1, the newest:** eight more minor versions of change for a fault that does not affect us.
- **An ignore entry for the audit:** right for `rmcp` on its merits, but it must be remembered and removed later. The update is small.

## Risks

- **The database does not open after the update.** The most serious one. Covered by the old-data tests, the trial below, and a
  backup before the first start on p620.
- **Rolling back.** Tried on 2026-12-31 with the old build (SQLite 3.51.3) and the trial build (3.54.1) on copies of the test
  database. Each read checked both integrity checks, the old lines and the new line:

  | Case | Result |
  |---|---|
  | New version writes, old version reads | passed |
  | New version crashes with unsaved `-wal` data, old version recovers it | passed |
  | Old version crashes with unsaved `-wal` data, new version recovers it | passed |
  | New version encrypts a plain database, old version reads it | passed |
  | Old version holds the database open while the new one writes | passed |
  | New version holds the database open while the old one writes | passed |

  The last two matter because an AI tool can keep an old MCP server running after the daemon is updated.
- **The bundled C code no longer builds in the Nix sandbox.** SQLCipher's source now comes from its own crate,
  `sqlcipher-src`. The `nix` job in CI builds the package.
- **Speed.** Not measured. No change is expected.

## Verification

- O1: the new version test, red with the old `Cargo.lock`
- O2: `tests/old_data.rs`, for the encrypted and the plain database, and the `db::` tests
- O3: the six cases above, run again with the final branch against `main`
- O4: `cargo audit` exits 0 on the branch once #262 is merged into it
- O5: `tests/mcp_flow.rs`
- After the merge, with the owner's OK: back up the database and its key on p620, deploy, then open an old meeting, search, and
  record a short test meeting
