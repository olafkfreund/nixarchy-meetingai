---
status: approved
issue: 260
spec: spec/2026-12-31-260-sqlite-rmcp-update.md
tiers:
  1: "heavy — the library under the encrypted database of meetings that cannot be made again"
  2: "standard — a dependency update that the MCP tests cover"
  3: "heavy — proves that the update can be undone without losing data"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # another provider than the implementer
files:
  - intent/2026-12-31-260-sqlite-rmcp-update.md
  - spec/2026-12-31-260-sqlite-rmcp-update.md
  - plan/2026-12-31-260-sqlite-rmcp-update.md
  - Cargo.toml
  - Cargo.lock
  - src/daemon/session/library.rs
  - src/db/encryption.rs # one new test only
  - tests/old_data.rs # the same content checks for both old databases
dependencies:
  - Cargo.toml
  - Cargo.lock
---

# Plan: a fixed SQLite under the encrypted meeting database

The app bundles SQLite 3.51.3 inside SQLCipher 4.14, which has RUSTSEC-2026-0459 (fixed in SQLite 3.54.0), and `rmcp` 3.8.0,
which has RUSTSEC-2026-0462 in a part we do not build. Approved decisions:

- `rusqlite` 0.44.0, which brings `libsqlite3-sys` 0.41.0, SQLCipher 4.21.0 and SQLite 3.54.1. Not 0.41: the audit accepts it,
  but its SQLCipher still holds SQLite 3.53.4.
- `rmcp` `=3.9.0`, with `rmcp-macros` 3.9.0 in the lock file.
- A test on the SQLite version that really runs, because the audit cannot see it.
- No change to the key, the encryption settings, the tables or the Rust version (1.99).
- p620 gets it only after a backup that was shown to open, and only with the owner's OK.

Correction to the spec: it says an old MCP server can keep the database open. It cannot; only the daemon opens it, and the
MCP server asks the daemon. Cases (e) and (f) of step 3 stay as an extra check.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 The app runs a SQLite of 3.54.0 or later, shown by the running library itself | the new version test in `src/db/encryption.rs` | pre-merge |
| O2 A database written by an earlier version opens with all its content, both encrypted and not yet encrypted | `tests/old_data.rs` and the `db::` tests | pre-merge |
| O3 A database used by the new version still opens in the version before it | the six cases of step 3 | pre-merge |
| O4 The audit reports no known vulnerability in `Cargo.lock` | `cargo audit` exits 0 on this branch, with #262 merged in | pre-merge |
| O5 AI tools can still read meetings through the MCP server | `tests/mcp_flow.rs` | pre-merge |

## Steps

1. `tests/old_data.rs`: today the plain database is checked for its header, its key file and one title only. Move the content
   checks of `data_written_before_the_rewrite_reads_back` into a helper and run it on both old databases, the plain one after
   it was converted, closed and opened again. See it pass with the old library. `src/db/encryption.rs` tests: add `the_bundled_sqlite_has_the_wal_fix`, which asserts `rusqlite::version_number() >= 3_054_000`,
   and see it fail. Then `Cargo.toml` `rusqlite` 0.40.2 → 0.44.0, `cargo update -p rusqlite`, and in
   `src/daemon/session/library.rs:223` compare `code.extended_code.get()` → verify by the new test, `cargo test --lib -- db::`,
   `cargo test --test old_data --test first_open`, and
   `series_commands_accept_rechecks_and_moves_items`, which covers a series name that is taken
   Deps: #262 merged, and `main` merged into this branch
   Traps: never regenerate `tests/fixtures/old-history`; keep `cargo update` to the named crates
   Skills: none
2. `Cargo.toml` `rmcp` `=3.8.0` → `=3.9.0`, then `cargo update rmcp-macros --precise 3.9.0` → verify by
   `cargo test --test mcp_flow` and `nix run --inputs-from . nixpkgs#cargo-audit -- audit` with exit 0
   Deps: 1
   Traps: without `--precise`, cargo takes `rmcp-macros` 3.17.1 and the build fails on `reject_cursor`
   Skills: none
3. No file changes. Build one throwaway test, not committed, against this branch and against `main`, and pass copies of
   `tests/fixtures/old-history` between the two builds → verify that all six pass: (a) new writes, old reads; (b) new exits
   without closing and leaves a `-wal` with data, old reads; (c) the same with old and new swapped; (d) new encrypts the plain
   database, old reads; (e) old holds the database open while new writes, then reads the line; (f) the same swapped. Every read
   checks `integrity_check`, `cipher_integrity_check`, an old line and the new line, and each build prints its SQLite version. For (b) and (c), make two copies before anything opens the result: without
   the `-wal` file the new line must be missing, with it the line must be there. Record the commit of both builds
   Deps: 1, 2
   Traps: copies only, never the real database
   Skills: none

## Post-merge

1. Ask the owner for the OK to deploy on p620.
2. Stop the daemon and copy `history.db`, its `-wal` file if there is one, and its key to a private folder.
3. Before deploying, prove the backup: open a second copy of it with the installed old version, as a throwaway daemon with its
   own folders. The last meeting and its transcript must be there. Leave the backup itself untouched.
4. Deploy, then open an old meeting, search for a word in it, and record a short test meeting. Delete the copy only when the owner agrees.

## Tests

The commands in the steps, then the whole Rust suite, clippy with `-D warnings` and rustfmt. On p620 use at most 12 test threads:
with more, about 15 tests fail under load. CI also builds the Nix package, which proves that the new SQLCipher source builds in
the sandbox.

## Rollback

Revert the commits and install the version before. Step 3 shows that it opens the database the new version has used. The backup
is the second line of defence.

## Deviations

- Step 2: `cargo update rmcp-macros --precise 3.9.0` had to run twice. The first run only moves `rmcp` in the lock file.

## Evidence

- 1 red: `cargo test --lib -- the_bundled_sqlite` with the old library → failed, SQLite 3.51.3
- 1: `cargo test --test old_data` with the old library and the stronger checks → 5 passed
- 1: `cargo test --lib -- db:: series_commands_accept` → 126 passed
- 1: `cargo test --test old_data --test first_open` → 6 passed
- O1: `cargo test --lib -- the_bundled_sqlite` → passed
- O2: `cargo test --test old_data` → 5 passed
- 2: `cargo test --test mcp_flow` → 3 passed
- 2: `nix run --inputs-from . nixpkgs#cargo-audit -- audit` → exit 0, no vulnerability
- O4: `nix run --inputs-from . nixpkgs#cargo-audit -- audit` → exit 0, no vulnerability
- O5: `cargo test --test mcp_flow` → 3 passed
- 3 red: `probe absent`, the crashed database without its `-wal` file → the new line is missing, in both directions
- 3: `probe`, new build `1a1272c` (SQLite 3.54.1) against old build `c5c9f42` (SQLite 3.51.3) → cases (a) to (f) passed
- 3: `probe` (a) → 3.54.1 write ok; 3.51.3 read ok
- 3: `probe` (b) → 3.54.1 crash, wal 263712 bytes; 3.51.3 without wal: line absent; 3.51.3 with wal: read ok
- 3: `probe` (c) → 3.51.3 crash, wal 263712 bytes; 3.54.1 without wal: line absent; 3.54.1 with wal: read ok
- 3: `probe` (d) → 3.54.1 write ok; 3.51.3 read ok
- 3: `probe` (e) → 3.54.1 write ok; 3.51.3 held it open, read ok
- 3: `probe` (f) → 3.51.3 write ok; 3.54.1 held it open, read ok
- O3: `probe`, the same run → cases (a) to (f) passed

## Review triage

- codex r1: 3 findings
- codex r1 F1 [blocker] the backup on p620 is never shown to open => fixed (plan/2026-12-31-260-sqlite-rmcp-update.md)
- codex r1 F2 [blocker] the test of the plain database can pass although content was lost => fixed (plan/2026-12-31-260-sqlite-rmcp-update.md)
- codex r1 F3 the crash cases can pass without recovering anything from the `-wal` file => fixed (plan/2026-12-31-260-sqlite-rmcp-update.md)
- codex-diff r1: 2 findings
- codex-diff r1 F1 [blocker] the evidence does not show what each rollback case observed => fixed (plan/2026-12-31-260-sqlite-rmcp-update.md)
- codex-diff r1 F2 the plain database test does not check the saved settings => fixed (tests/old_data.rs)
