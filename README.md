# neoc-vnd-sqlx-postgres

[![Live CI status](https://github.com/flying-dice/neoc-vnd-sqlx-postgres/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/flying-dice/neoc-vnd-sqlx-postgres/actions/workflows/ci.yml)

<a href="https://github.com/flying-dice/neoc-vnd-sqlx-postgres/actions/workflows/ci.yml">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/flying-dice/neoc-vnd-sqlx-postgres/metrics/dashboard.dark.svg">
    <img alt="Module health dashboard from the main-branch CI runs" src="https://raw.githubusercontent.com/flying-dice/neoc-vnd-sqlx-postgres/metrics/dashboard.light.svg" width="420">
  </picture>
</a>

The dashboard is read from this repository's dedicated `metrics` branch. For now its snapshot is made by hand: NeoC's
pinned metrics reporter is run manually over real CI results and the output pushed to that branch. Automatic publishing
from each CI run is NeoC's shared metrics publisher ([NeoC PR #127](https://github.com/flying-dice/neoc/pull/127)), which
is pending upstream, so the snapshot can lag the latest run; this README carries no figures of its own. The CI badge above
is live.

`sqlx_postgres` is PostgreSQL for [NeoC](https://github.com/flying-dice/neoc): a native module, over the
[sqlx](https://github.com/launchbadge/sqlx) crate's pure-Rust driver, built as a shared library
(`neoc-sqlx_postgres.so`, `.dylib` on macOS) that `neoc` loads with `require("@sqlx_postgres")`. It is the
`vnd:sqlx_postgres` module that NeoC linked in (its source is in this repository's history, and was in `_legacy/`
until this port), with the same four operations, parameters, rows and typed errors.

```luau
local sqlx_postgres = require("@sqlx_postgres")   -- an alias for the library, see "Get the library"
local db = assert(sqlx_postgres.open("postgres://postgres@127.0.0.1/test"))
db:execute("CREATE TABLE users (id INT PRIMARY KEY, name TEXT)")
db:execute("INSERT INTO users (id, name) VALUES ($1, $2)", 1, "alice")
local rows = assert(db:query("SELECT id, name FROM users"))
print(rows[1].id, rows[1].name)    -- 1  alice
db:close()
```

## The API

| | |
|---|---|
| `sqlx_postgres.open(url)` | a pool of connections to one database, the first made before it returns: `(Database?, OpenError?)` |
| `db:execute(sql, ...)` | one statement, the arguments after the SQL bound to `$1, $2, ...`: the rows it changed |
| `db:query(sql, ...)` | one SELECT: every row, in order |
| `db:query_one(sql, ...)` | one SELECT: its first row, or `nil` and no error when there is none |
| `db:close()` | closes every connection, waiting for the ones in use; later calls fail with `closed`, closing again does nothing |

The declarations are [`types/sqlx_postgres.d.luau`](types/sqlx_postgres.d.luau), generated from the Rust signatures.

- **Placeholders** are Postgres's: `$1, $2, ...`. A boolean binds as `BOOL`, a whole number as `INT8`, any other number as
  `FLOAT8`, a string as `TEXT` when it is UTF-8 and as `BYTEA` otherwise, a buffer as its bytes. A `nil` binds `NULL` as
  an `INT8` (Postgres refuses that for a `TEXT` column: write `NULL` in the SQL there). Fewer values than placeholders
  is the server's `database` error; a value past the last placeholder is not used. Casts work as usual (`$1::int`).
- **Rows** are tables from column name to value: `BOOL` a boolean, `INT2`/`INT4`/`INT8` and `FLOAT4`/`FLOAT8` numbers
  (an `INT8` past 2^53 loses its low bits), `BYTEA` a string byte for byte, `TEXT`/`VARCHAR`/`CHAR(n)`/`NAME`/`citext`
  strings. `NULL` is `nil`: the key is absent. Any other type is the error `unsupported_column`: cast it to text in the
  SQL (`SELECT created_at::text`, `SELECT data::text` for `JSON`/`JSONB`, `SELECT id::text` for `UUID`).
- **Errors** are typed, `err.kind` narrowing in luau-lsp. `open` returns `invalid_url` or `connect`. A call returns
  `closed`, `constraint` (with `violation`: `unique`, `foreign_key`, `not_null`, `check` or `exclusion`, and the SQLSTATE
  `code`), `database` (the server refused the statement; `code` is the SQLSTATE), `connection`, `pool_timed_out`,
  `unsupported_column`, `decode` or `other`. A wrong argument (SQL or a parameter that is not a boolean, a number or a
  string) is raised, naming it.
- **No TLS.** This build has no TLS stack: connect to plaintext servers only.

### What differs from the linked `vnd:sqlx_postgres`

- **A call blocks.** A native module cannot yield (v0.3.0 modules have no mlua `async`), so every call, `open` included,
  **blocks the script until the server has answered**. sqlx's own limits still apply: connecting and waiting for a free
  connection give up after 30 seconds, and sqlx retries a refused connection until then, so `open` on a port nothing
  listens on returns its `connect` error after 30 seconds. Other coroutines of the script do not run meanwhile. The
  pool's work (at most 10 connections, sqlx's default) runs on a runtime of the module's own, two threads named
  `neoc-sqlx-postgres`, started on the first `open` and kept for the life of the process.
- **Required through an alias, granted by library name.** `require("@sqlx_postgres")` instead of
  `require("vnd:sqlx_postgres")`, and `--allow sqlx_postgres` instead of the built-in's grant. The names inside the API
  keep their underscore: the module is `sqlx_postgres`, its errors say `sqlx_postgres.open` and
  `sqlx_postgres.Database:execute`.
- **The process's full power.** A native library is not sandboxed: a script that holds the grant can reach any server the
  machine can, and the module has no host allow-list of its own. Grant it to the apps that need it, and no others.

Nothing else differs: the operations, the parameter and row types, the error kinds and their fields are the linked
module's.

## Get the library

Each release has one archive per machine, with a `.sha256` next to it. Download it once per machine, into a `native/`
folder in your project:

| machine | `t` | `e` |
|---|---|---|
| Linux x86-64 | `x86_64-unknown-linux-gnu` | `so` |
| Linux arm64 | `aarch64-unknown-linux-gnu` | `so` |
| macOS arm64 | `aarch64-apple-darwin` | `dylib` |
| macOS x86-64 | `x86_64-apple-darwin` | `dylib` |

```sh
v=0.1.0 t=x86_64-unknown-linux-gnu e=so   # your machine's row
a=neoc-sqlx_postgres-$v-$t.tar.gz
u=https://github.com/flying-dice/neoc-vnd-sqlx-postgres/releases/download/v$v
curl -fsSLO "$u/$a" && curl -fsSLO "$u/$a.sha256" && shasum -a 256 -c "$a.sha256" &&
  mkdir -p native && tar xzf "$a" -C native "neoc-sqlx_postgres.$e" "types/sqlx_postgres.d.luau" &&
  mv "native/neoc-sqlx_postgres.$e" "native/sqlx_postgres.$e" && rm "$a" "$a.sha256"
```

Nothing is unpacked unless both downloads succeed and `shasum` prints `OK`. Alias the library in your project's
`.luaurc` (`{ "aliases": { "sqlx_postgres": "./native/sqlx_postgres" } }`), require it as `require("@sqlx_postgres")`,
and grant it by its library name, in the project's `neoc.json` (`{ "allow": ["sqlx_postgres"] }`) or on the command line:
`neoc run --allow sqlx_postgres main.luau`. The older bare-name lookup (`require("sqlx_postgres")` with `LUA_CPATH`)
still works in v0.3.0 but is deprecated and retired after it. Don't commit `native/`. Native modules aren't supported on
Windows. [NeoC's native-modules guide for v0.3.0](https://github.com/flying-dice/neoc/blob/v0.3.0/_docs/native-modules/neoc.md)
has the rest.

The archive's declarations, now at `native/types/sqlx_postgres.d.luau`, declare `require("sqlx_postgres")` only, so
luau-lsp rejects `require("@sqlx_postgres")` with them as they are. Leave that file as it is and give luau-lsp a copy that
also accepts the alias, in place of it:

```sh
awk '{ print } $0 == "declare require: ((path: \"sqlx_postgres\") -> sqlx_postgres)" { printf "\t& ((path: \"@sqlx_postgres\") -> sqlx_postgres)\n" }' \
  native/types/sqlx_postgres.d.luau > sqlx_postgres.alias.d.luau
```

## Moving from the linked `vnd:sqlx_postgres`

An app that used the built-in module changes three things, and nothing in its SQL:

1. `require("vnd:sqlx_postgres")` becomes `require("@sqlx_postgres")`, with the alias in `.luaurc` (above).
2. The grant is the library's name: `--allow sqlx_postgres`, or `{ "allow": ["sqlx_postgres"] }` in `neoc.json`.
3. A call blocks instead of yielding: code that ran several queries from coroutines at once now runs them one after
   another.

The repository's earlier contents, the module as a crate of NeoC's workspace, are in git history: `_legacy/` was the
whole crate, and `git show f7c545e^:src/lib.rs` is its source before it moved there.

## Releasing

`release.yml` (NeoC's reusable `native-module-release.yml` at v0.3.0) builds the library for Linux x86-64 and arm64 and
macOS arm64 and x86-64, checks each with that NeoC release's `neoc`, packages `neoc-sqlx_postgres-<version>-<target>.tar.gz`
(the library, `types/sqlx_postgres.d.luau`, `manifest.json`) with its `.sha256`, specs each unpacked archive, and on a tag
`v<version>` (this crate's `Cargo.toml` version, now `0.1.0`) attaches them to the GitHub release.

- Tag the next version no release has used: releases already published for this repository, and their assets, are never
  touched, and a tag is never moved. The first release of this port is `v0.1.0`; check `gh release list` first, and move
  `version` in `Cargo.toml` past anything already there.
- Running `release.yml` by hand against `main` is a packaging rehearsal: it builds and checks the archives and publishes
  nothing.

## Develop

Every check runs in the neoc module kit, the image of the NeoC version this module builds against (`:0.3.0`), from the
repository root. It builds what it tests and writes reports to `bench/out/`:

```sh
kit() { docker run --rm -v "$PWD:/work" -v neoc-kit-cache-sqlx-postgres:/cache ghcr.io/flying-dice/neoc-module-kit:0.3.0 "$@"; }
kit doctor --strict             # the pins and the DRY rules, as CI checks them; builds nothing
kit spec                        # bench, then every feature against the built library
kit spec --coverage --no-bench  # feature coverage of src/
kit coverage-units              # unit coverage of src/
kit lint                        # rustfmt's default style and clippy -D warnings
kit units -- --save-baseline=before                      # instructions per call; then -- --baseline=before
```

`NEOC_REGENERATE=1 cargo test --no-default-features --lib` rewrites the declarations after an API change.

**What the tests run against.** A PostgreSQL server is not something CI has, so the spec, the unit tests and the unit
benches use [`tests/support/pgwire.rs`](tests/support/pgwire.rs), a loopback server on a free port that speaks the wire
protocol's startup and extended query protocol (the one sqlx uses) and answers the statements a scenario registers. It
is not a database and runs no SQL; it checks the half the module owns: the parameter types and bytes the module sends,
and how it reads every kind of value a server sends, and it refuses SQL it was not told about with `42601`, as a server
refuses SQL it cannot parse. The bench uses the same idea in Python, [`bench/server.py`](bench/server.py), started by the
bench script. What a fixture cannot say is SQL semantics, so the legacy crate's script for a real server is kept as the
unit test `against_a_server` in `src/lib_tests.rs`, ignored unless `NEOC_TEST_POSTGRES_URL` names a server (it creates and
drops its own tables, `exec_t`, `exec_null` and `q_types`; use a disposable one). That test is old source, not rewritten
for this port. The example below is test-only: it starts a throwaway container and stops it, whatever happens, by the ID
`docker run` returned for it (never by a name that could match someone else's container), publishes the port on loopback
only with a port Docker picks, and uses a dummy password.

```sh
cid=$(docker run -d --rm -e POSTGRES_PASSWORD=dummy-test-only -p 127.0.0.1::5432 postgres:16-alpine) || exit 1
trap 'docker stop "$cid" >/dev/null 2>&1' EXIT
until docker exec "$cid" pg_isready -q -h 127.0.0.1 -U postgres; do sleep 1; done   # TCP: the init-time server has none
port=$(docker port "$cid" 5432/tcp | head -n1 | sed 's/.*://')
NEOC_TEST_POSTGRES_URL="postgres://postgres:dummy-test-only@127.0.0.1:$port/postgres" \
  cargo test --no-default-features --lib against_a_server -- --ignored
```

Run it in a shell of its own (or a subshell, `( ... )`) so the `trap` fires when it ends. It sets the URL explicitly and
nothing else: no `PG*` or other inherited connection settings are read by the test.

**Performance.** `kit bench` times `execute`, `query` (10 and 1000 rows) and `query_one` through the module, and `kit
units` counts instructions per call. The reference is a real client, [pgmoon](https://github.com/leafo/pgmoon) v1.18.0,
pinned to its tag's commit in `bench/kit.toml` and run as published on the kit's LuaJIT. Both sides talk to the same
simulated PostgreSQL wire peer, [`bench/server.py`](bench/server.py), and the bench checks the results each side gets.
`execute_insert`, `query_small` and `query_large` are gated against pgmoon; the threshold is `max_ratio` in the `[bench]`
table of [`bench/kit.toml`](bench/kit.toml) (read it there: this README does not copy it, and it is unchanged by the move
to a real reference). pgmoon has no `query_one`, so that operation has no reference and is only the module's own timing.

What the comparison is, and is not: it measures the module's per-call cost against pgmoon's, over loopback, against a
peer that answers from canned results. It is not a database benchmark (there is no query planning, disk or network), and
pgmoon is pure Lua in LuaJIT while this module blocks the script on a Rust runtime, so the ratio is a fair look at
client overhead and nothing more. It is not a pass: in one local run (a single machine, historical, not a promise)
`execute_insert` was 1.569x and `query_small` 2.252x pgmoon's time, both over the unchanged gate, and `query_large` was
1.066x, within it. Those two operations fail the bench's gate as it stands; the current figures are the bench's output
(`bench/out/bench.md`) and the CI run, not this paragraph.

**Against a real server.** The kit and CI never touch a real PostgreSQL. As a separate, manual check outside CI, the
module's open, bind, write, query, `nil` result and close were run once against native PostgreSQL 16 in its own
short-lived, isolated container; that is a record of a check, not something the repository re-runs.

Two agent skills come with the repository (`git clone --recurse-submodules`, or `git submodule update --init` in a
clone), linked for Claude Code from `.claude/skills/`: [neoc-module-dev](.agents/skills/neoc-module-dev/SKILL.md) and
[fd-build](.agents/skills/fd-build/SKILL.md).

## NeoC version

This module builds against NeoC v0.3.0, pinned in the places the kit refuses to see differ: `neoc-module` and
`neoc-module-spec` in `Cargo.toml` (`tag = "v0.3.0"`, locked in `Cargo.lock`), `ci.yml` (`native-module-ci.yml@v0.3.0` with
`neoc: 0.3.0`), `release.yml` (`native-module-release.yml@v0.3.0` with `neoc: 0.3.0`) and the kit image (`:0.3.0`). To move to a
newer NeoC, change all of them together and run `cargo update -p neoc-module -p neoc-module-spec`.

## Licence

MIT or Apache-2.0, at your option, as NeoC: [LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE).
