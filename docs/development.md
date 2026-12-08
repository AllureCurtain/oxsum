# Development guide

## Requirements

- Candidate bundles: `python3 scripts/test-candidate-bundle.py` checks negative
  byte/provenance fixtures; `python3 scripts/candidate_bundle.py validate
  <bundle-directory> --sha <sha> --online` checks downloaded artifacts against
  their successful GitHub candidate and full-CI runs. `--online` needs `gh`;
  omitting it checks local consistency only. `VERIFY_CONSUMER_OUTPUT=<new-dir>
  scripts/check-verify-consumer.sh` retains the exact installed SDK tarball.
  The clean consumer also runs `node --test scope.test.mjs` against that same
  installed package: retained origin/head/key, required price/sale bindings and
  lossless raw JSON checks. See `examples/verify-consumer/README.md`.

- Image promotion: `python3 scripts/test-candidate-promotion.py` tests refusal,
  immutable identity and credential boundaries without registry access.
  `python3 scripts/test-candidate-promotion.py --local-registry <new-output-dir>`
  exercises a task-owned loopback registry using the script's explicitly pinned
  image (must already be local). `scripts/promote-candidate.py` consumes saved
  candidate bytes; production requires `gh` plus secret-store exports
  `OXSUM_REGISTRY_USERNAME` and `OXSUM_REGISTRY_TOKEN`, never a root `.env` load.
  See [the promotion runbook](self-hosted-release.md) for selectors and receipts.

- Digest deployment: `python3 scripts/test-candidate-deploy.py` exercises
  runtime evidence, immutable plans, Compose rendering, refusal and managed
  state transitions. Its loopback HTTP fixture uses a mocked Docker state model;
  it is not an application-image deployment. `scripts/deployment_plan.py`
  validates candidate provenance and published digest with read-only registry
  authority; `scripts/deploy-candidate.py` applies only trusted plans on Linux.
  See [the deployment/rollback runbook](self-hosted-upgrade.md). No helper builds
  or publishes an image. `OXSUM_IMAGE_REF` is the shared Compose image input;
  `SMOKE_VERSION_OUTPUT` retains observed candidate runtime JSON.

- Candidate validation: `python3 scripts/test-candidate-ci.py` exercises the
  full-CI evidence gate without credentials. `scripts/check-candidate-ci.py
  --sha <40-character-sha> --repository AllureCurtain/oxsum --output ci.json`
  requires authenticated `gh` and refuses absent, failed or skipped heavy
  checks. The release workflow runs the image smoke automatically; see
  [self-hosted-release.md](self-hosted-release.md).

- Rust stable: no toolchain pin — rustup uses whatever `stable` resolves to. The workspace MSRV is `rust-version = "1.98"` in the root manifest; cargo will refuse to build on anything older.
- Rustfmt: the pinned nightly in `rustfmt-nightly` (currently `nightly-2026-11-01`) with the `rustfmt` component. `scripts/fmt.sh` prints the `rustup toolchain install` command when it is missing. The nightly is needed for `imports_granularity` and `format_macro_matchers`, which stable ignores.
- Docker: runs local PostgreSQL 17, also used by doubleentry's Postgres tests

On Windows with Git Bash, Git's own `/usr/bin/link` shadows MSVC's `link.exe` and linking fails with `link: missing operand`. Either build inside a VS Developer shell, or export the `vcvars64.bat` environment into the current shell first.

## First setup

```bash
cp .env.example .env
docker compose up -d
cargo build --workspace
```

Initialize the Business owner through the [installation runbook](self-hosted-install.md)
and use `/app/business` with that owner's session. Fresh business policy is
invite-only; `OXSUM_SIGNUP` is a legacy parsed value, not authorization to create
customers. Use isolated fixtures for tests and retain the root `.env` separately.

### Formatting

Format with `scripts/fmt.sh`, never bare `cargo fmt`. The script reads
`rustfmt-nightly`, formats only the workspace's own crates and is the same
entry point the CI `fmt` job and `.githooks/pre-commit` use, so a local run and
a CI run cannot disagree about the formatter version. `scripts/fmt-check.sh`
is the read-only form.

- **Why nightly.** `imports_granularity = "Module"` and
  `format_macro_matchers = true` in `rustfmt.toml` are unstable options; stable
  rustfmt silently ignores them, so a stable run would pass CI while leaving
  the import rules unenforced.
- **Why not `cargo fmt --all`.** `crates/doubleentry` is vendored upstream
  code and must keep its layout. The script passes an explicit `-p` list and
  never formats it.
- **Upgrading.** Change the one line in `rustfmt-nightly`, run
  `scripts/fmt.sh`, and commit the version bump with the resulting diff as its
  own PR. CI reads the branch's version file, so the upgrade PR is formatted by
  the new version while every other PR stays on the old one.

### Lints

The CI `clippy` job runs `cargo clippy --locked --workspace --all-targets -- -D
warnings`. Locked resolution rejects a stale committed `Cargo.lock` before a
build can repair it locally. Commit dependency-edge repairs with the lockfile;
a successful unlocked build does not validate the committed dependency graph.
Workspace lints are declared once in `[workspace.lints]` of the root
manifest; every member opts in with `[lints] workspace = true`, so a new crate
inherits them by adding the same table. The current set is:

- `unsafe_code = "forbid"` — no member may add an `unsafe` block.
- `missing_docs = "warn"` — every public item and module carries `///`/`//!`
  documentation (exception: `crates/doubleentry` is vendored and has its own
  layout and lints).
- `unwrap_used = "warn"` and `expect_used = "warn"` — a panic must be a
  deliberate, documented decision; a poisoned lock uses a targeted
  `#[expect(clippy::expect_used, reason = "...")]` instead of an `#[allow]`.

Warnings are errors under CI's `-D warnings`, so a new warning fails the PR even
when the local `cargo clippy` run only printed it. Run the same command with
`-D warnings` before pushing.

### One-time setup

```bash
scripts/setup-dev.sh
```

installs the nightly rustfmt pinned in `rustfmt-nightly`, sets
`core.hooksPath` to `.githooks` and runs `scripts/fmt-check.sh` once. Re-run it
after `rustfmt-nightly` is bumped. It is idempotent and changes nothing outside
this clone's git config and the rustup toolchain list.

### Pre-commit hook

`.githooks/pre-commit` runs `scripts/fmt-check.sh` (the pinned nightly) plus a *scoped* `cargo clippy`
— only the crates the staged files touched, never the whole workspace — so a
docs-only commit costs seconds, not minutes. Manifest changes (`Cargo.toml`,
`Cargo.lock`, `.cargo/config.toml`) still lint everything; `web/`, `docs/`,
`.github/` and other non-Rust paths skip clippy entirely (the frontend gate is
the Dockerfile's `frontend` stage and the CI `frontend` job). A staged
`web/src/locales/*.json` also runs `web/tests/locale-integrity.test.mjs`.
`scripts/setup-dev.sh` installs it; by hand it is:

```bash
git config core.hooksPath .githooks
```

`git commit --no-verify` bypasses it when needed. `scripts/test-pre-commit.sh`
verifies the path-to-crate mapping with stubbed git output."

### Demo data

`OXSUM_DEMO_SEED=true cargo run -p oxsum-server -- seed` fills a fresh deployment with a believable world and exits
without serving: the `admin@oxsum.local` owner and a second member `dev@oxsum.local` (both under
the password `admin-password`), the member under a committed-spend budget, three API keys —
the owner's full key, a `staging` key capped and allowlisted to the first catalog model, and the
member's `experiments` key — three manual-rail top-ups, a month of settled gateway turns in every
settlement kind (`usage`, `capped`, `unpriced`, all with real `Settlement` descriptions the
verifier recomputes), one hold left in flight for the sweeper, an organization-scoped discount,
and a finalized statement for the month that just ended. The run prints the login credentials and
the owner key's secret — the only place that secret is ever shown.

Seeded request ids are deterministic (`seed-<day>-<n>`) so the demo reads the same everywhere,
and the seeded posting dates spread from today back through the whole previous month, which is
what fills the usage page's rollup and last month's statement. The command is idempotent: a second run finds the
demo account and prints "already seeded" without writing anything. It needs `DATABASE_URL` and
`OXSUM_DEMO_SEED=true` — the explicit opt-in (issue #619) — and it refuses a database that
already holds organizations: demo data is for a fresh install, never a deployment with real
books. With `OXSUM_SECRET_KEY` set and no catalog at all, the seed creates the demo channel
first — `demo`, two priced models (`demo-chat`, `demo-reasoner`) and a deliberately unreachable
upstream URL, because the demo serves seeded history rather than live traffic — so the turns and
the statement are written (issue #330). Without the key it seeds against whatever catalog the
deployment already serves, or writes the world with no turns when the catalog is empty: a channel
row cannot be created without a key to seal its credential.

### The statement lifecycle, end to end

A delinquent organization walks four states, and one test asserts all four
(`the_statement_lifecycle_suspends_and_reinstates` in
`crates/server/tests/server/statements.rs`). Against a running deployment the same walk
is four operator steps:

1. **Finalize** — `POST /api/v1/admin/statements` with `{"period": "2026-09"}`
   builds the draft for every organization with usage that month; `POST
   /api/v1/admin/statements/{id}/finalize` (`{"idempotencyKey": …}`) freezes the
   terms snapshot, the due date and the proof window. `paymentStatus` is
   `pending`.
2. **Overdue** — the `statements` job flips a pending finalized statement whose
   due date passed to `overdue` (`overdue_at` first-set). Until the job runs, a
   read does the same flip lazily.
3. **Suspended** — the same job's dunning sweep suspends an organization whose
   statement stands past `due_date + dunningGraceDays` (`dunningGraceDays` must
   be set on the organization; the admin PATCH turns it on). `suspendedAt` shows
   on `GET /api/v1/admin/organizations`, the statement moves to `suspended`, and
   `organization.suspended` goes out on the outbound webhooks. A manual
   suspension is never the sweep's to lift.
4. **Reinstated** — a top-up repays the drawn credit line; the reconcile that
   follows every money-in walks the statement to `paid`, and the next sweep
   lifts the suspension it placed.

The test uses zero-day terms and zero-day grace so the four steps fit one run; a
deployment normally leaves days between them. `cargo nextest run -p
oxsum-server --test statements` is the check.

### Test database isolation

For Docker-backed tests on an isolated cluster, set `OXSUM_CALA_TEST_CONTAINER`
to the same container targeted by `DATABASE_URL`. Runtime-role and backup/restore
drills use that explicit name or service ID, including CI's PostgreSQL service.
The installer drill only falls back to known local Compose names when the
variable is absent; an invalid explicit target fails rather than silently skips.

Server integration tests that launch `oxsum` use
`crates/server/tests/support/binary.rs`: nextest's runtime executable path
takes precedence over Cargo's build-time path. CI extracts test archives into
a different directory, so `env!("CARGO_BIN_EXE_oxsum")` alone is not portable.
Use `cargo nextest archive` followed by `cargo nextest run --archive-file`
when changing these subprocess tests (issue #684).

Each crate's integration tests live in ONE aggregate binary — `tests/server.rs`
and `tests/core.rs` — that pulls every former `tests/*.rs` file in as a
submodule (issue #998). Cargo compiles each `tests/*.rs` file into a standalone
binary that statically embeds `oxsum_server` (~127 MB); 200+ files plus kept
fingerprints pushed `deps/` past 100 GB, so the suites were folded into one
binary per crate (each submodule still keeps its own app + fixtures and its own
module namespace, so `nextest` still lists tests as `cache::name` etc.). When
adding an integration test, put it in an existing submodule under
`tests/server/` or `tests/core/` (or add a new file there plus a matching
`#[path] mod` line in the aggregate) — do not add a new top-level `tests/*.rs`
file, which would restore the per-file binary.

Select a module with its anchored test prefix, for example
`cargo nextest run -p oxsum-core --test core -E 'test(/^bundle_upgrade::/)'`
or `cargo nextest run -p oxsum-server --test server -E 'test(/^(plans|refunds)::/)'`.
The former per-file `--test <suite>` and `binary(<suite>)` selectors no longer
exist. For one test use its complete module-qualified name.

**Run the database-backed suites with `cargo nextest`, never bare
`cargo test`** (issue #1207). `cargo test` compiles each test binary serially
and runs doctests the workspace never wrote for the aggregate binaries; nextest
lists and runs the same modules in parallel and is what CI's shards execute, so
a local `cargo test --test server` answers a different (slower, differently
ordered) suite than the gate. The only `cargo test` survivors are the
process-shared modules below — they are excluded from the aggregate's nextest
profile on purpose.

**Waiting for off-path work and flaky tests** (issue #1216). A test that
polls for something the server finishes off the request path (a settlement,
an idempotency record leaving `in_flight`, a cache row) loops until
`oxsum_testkit::settle_deadline()` — a 30-second wall-clock deadline — rather
than a fixed iteration count. The old `250 × 20 ms` budget, about five seconds,
was shorter than one connection wait can take on a loaded shard (test pools
keep sqlx's 30-second acquire timeout). A passing test
returns on the first probe that sees the row, so it is no slower. There are no nextest retries. If a test has to be quarantined,
add a `[[profile.default.overrides]]` entry with `retries` to
`.config/nextest.toml` that names that single test exactly, and link a tracking
issue. Never add a blanket retry: most suites guard money, refunds, migrations
or concurrency, and a retry hides a real race just as well as a slow runner.

The process-shared modules use the ordinary test harness:
`cargo test -p oxsum-core --test core generative:: -- --test-threads=4`
(and separately `seed::` and `jobs::`), plus
`cargo test -p oxsum-server --test server jobs:: -- --test-threads=4`.
CI runs the same modules from extracted aggregates with
`python3 scripts/run-shared-suites.py <extracted-deps-directory>`.
The runner requires DATABASE_URL, exactly one aggregate executable per crate,
nonempty module inventories and successful execution of every discovered test.
`--check-only` validates the inventory without running database tests.

Each integration-test suite (`crates/server/tests/server/*.rs`, `crates/core/tests/core/*.rs`)
gets its own scratch PostgreSQL database, so suites never share mutable state
and repeated runs cannot accumulate residue (issue #226). The helper lives in
`crates/testkit`: a test file's `url()` calls
`oxsum_testkit::suite_db_url("<file_stem>")`, which on first use creates
`oxsum_test_<slug>_<unix_timestamp>` through an admin connection derived from
`DATABASE_URL` (same server and credentials, `postgres` maintenance database)
and returns a URL pointing at it. When the suite's process exits, the scratch
database is dropped (best-effort; a crashed run may leave a timestamped
`oxsum_test_*` database behind, identifiable by name).

Consequences:

- The shared development database stays clean: test organizations, ledger
  schemas, and test-sealed channels now live in scratch databases that are
  dropped after the run. `cargo run -p oxsum-server` is no longer blocked by
  test fixtures.
- Suites that scan all tenant ledgers (the admin suite is the heavy case) only
  ever see their own organizations, so suite time no longer degrades across runs.
- No new environment variables: `DATABASE_URL` remains the single knob. Without
  it, the database tests skip automatically, as before.

If a run is interrupted and leaves `oxsum_test_*` databases behind, drop them
manually; the reset script below is still available for the development
database itself.

Cleanup is self-healing since #271: before creating its own scratch database a
suite drops every `oxsum_test_*` older than 24 hours off the same admin
connection, so a crashed run's residue is collected by the next run rather than
left to accumulate. The doubleentry Postgres suite does the same for `de_*`
databases on a `DATABASE_URL`/`DOUBLEENTRY_DATABASE_URL` cluster, reading each
v7-uuid name's embedded timestamp so a live neighbour is never matched. For an
immediate cleanup — the cluster already heavy, or a one-off check —
`scripts/drop-test-scratch.sql` drops both families by name pattern:

```bash
psql -d postgres -f scripts/drop-test-scratch.sql
# or against the Compose database directly:
docker exec -i oxsum-postgres-1 psql -U postgres -d postgres -f - < scripts/drop-test-scratch.sql
```

### Retained development fixtures

Cala integration uses fresh isolated databases. Customer fixtures add shared
account, effect and evidence rows, never customer schemas. Preserve databases
and experiment records when a task requires retention; set
`OXSUM_TEST_RETAIN_DATABASES=1` for the aggregate test harness. Existing databases
are not reset or silently converted by this candidate. The legacy
`reset-dev-database.sql` now refuses a Cala database before any destructive SQL.
Choose a new database for a clean run and explicitly run `--migrate-only`.

`crates/doubleentry` Postgres tests run against throwaway containers by default, started by testcontainers — but only when neither `DOUBLEENTRY_DATABASE_URL` nor `DATABASE_URL` is set (in the environment or `.env`; the suite loads `.env` itself since #277). With the local `.env` carrying `DATABASE_URL` this path is already skipped in day-to-day work. When the container path does run, an interrupted run or a Docker restart can leave the container behind — Ryuk's removal is best-effort — so `scripts/clean-testcontainers.sh` sweeps `org.testcontainers.managed-by` containers older than an hour (`MIN_AGE_MINUTES` to tighten, `--drop` to act; issue #277). The suite's deferred-sequencing tests still prefer a dedicated container even when `DATABASE_URL` points at a shared cluster — a neighbour's open transaction stalls the sequencing watermark and the conformance suite can read wrong, not just slow — so the shared-cluster path is the Docker-less fallback, never the default when Docker answers. External-mode residue is collected by the same external sweep the workspace suites use (issue #271): `scripts/drop-test-scratch.sql` drops `de_*` databases by name pattern, and the CI step runs it before every suite — no in-process sweep serializes teardown.

### Debug info in dev builds

`.cargo/config.toml` sets `[profile.dev] debug = 1` — line tables, not full debuginfo. This is not a speed preference: at full `debug = 2` the `liboxsum_server` rlib grows past 4 GB, and the COFF archive index cannot address members beyond 4 GiB, so `cargo build -p oxsum-server` fails at link time with a hundred-odd unresolved oxsum_server symbols (issue #176). Line tables keep file:line in backtraces while staying well under the limit. Anyone who needs full debuginfo for a session can override per invocation — `CARGO_PROFILE_DEV_DEBUG=2 cargo build ...` — knowing the resulting rlib may not link on MSVC.

### x402 facilitator sidecar

The real x402 rail (issue #282) delegates verify/settle to an [x402-rs facilitator](https://github.com/x402-rs/x402-rs) — a standalone service, deliberately not an in-process crate, so chain RPC connections and signer keys stay out of the billing binary. The commented `facilitator` service in `compose.yaml` runs `ghcr.io/x402-rs/x402-facilitator`; it wants a `facilitator.config.json` at the repo root naming chains, signer keys and RPC endpoints:

```json
{
  "chains": {
    "eip155:84532": {
      "eip1559": true,
      "signers": ["$FACILITATOR_PRIVATE_KEY"],
      "rpc": [{ "http": "https://sepolia.base.org" }]
    }
  },
  "schemes": [{ "scheme": "exact", "chains": ["eip155:84532"] }]
}
```

`OXSUM_X402_NETWORK` uses the V1 network name (`base-sepolia` for the CAIP-2 `eip155:84532` chain above); `OXSUM_X402_ASSET` is the USDC contract on that chain, `OXSUM_X402_PAY_TO` the deployment's receiving address. Base Sepolia USDC is free from the Circle faucet, so a full real-rail exercise costs nothing. Without any of this the stand-in verifier (`OXSUM_X402_VERIFYING_KEY`) still covers local development and every test suite.

A settle the facilitator refuses — `success: false` on `/settle`, or an unreachable sidecar — leaves the deposit `confirmed` and records why on `deposits.meta.settleRefusal`: the facilitator's `error_reason` when it answered, a local transport note when it did not. The row's `payment_ref` (the signed `nonce`) keeps the claim, so a retry under the same authorization re-attempts the settle rather than double-crediting; the caller still sees a plain `FORBIDDEN`.

#### Real x402 rail exercise

A full end-to-end run — a real signed authorization verified and settled on-chain — is a cheap recipe. `scripts/x402_sign.py` produces the wire `payment` string for `POST /api/v1/topups/x402`; the hosted facilitator `https://facilitator.x402.rs` already serves `base-sepolia` under the V1 `exact` scheme, so no local sidecar is needed:

```bash
# .env carries the rail's four vars:
#   OXSUM_X402_FACILITATOR_URL=https://facilitator.x402.rs
#   OXSUM_X402_NETWORK=base-sepolia
#   OXSUM_X402_ASSET=0x036CbD53842c5426634e7929541eC2318f3dCF7e   # USDC on Base Sepolia
#   OXSUM_X402_PAY_TO=<the deployment's receiving address>

cargo run -p oxsum-server &

WIRE=$(PAYER_KEY=<the payer's secp256k1 key> \
       PAY_TO=$OXSUM_X402_PAY_TO \
       AMOUNT_MINOR=5000000 \
       python3 scripts/x402_sign.py)

curl -X POST http://127.0.0.1:3000/api/v1/topups/x402 \
  -H "Authorization: Bearer <org api key>" \
  -H "content-type: application/json" \
  -d "{\"payment\":\"$WIRE\",\"amountMinor\":5000000}"
# → {"data":{"entryId":…,"logIndex":…,"isNew":true}} and the deposit row
# carries the on-chain tx hash on `facilitator_tx_hash`.
```

A successful run was exercised against Base Sepolia on 2026-10-25 (issue #372) — transaction `0xe25f9c399dbb2f620d236246ac382b8d7cf9760bc6ec4d184442a7bff0cc4038` on `https://sepolia.basescan.org` — which is historical **testnet** evidence in [the rail matrix](rails.md), not a live-money certification. The wallet needs only faucet USDC; the facilitator fronts the gas.

Two wire details the script exists to absorb, both of which cost a debugging round-trip during bring-up:

- The USDC Base Sepolia contract's EIP-712 `name` is the string `"USDC"`, **not** `"USD Coin"` — Circle renamed between FiatToken v1 and v2, and the domain separator commits to whichever string the contract signed under. A signer using the wrong name produces a valid-looking signature that `ecrecover` rejects at settle time with `FiatTokenV2: invalid signature`.
- `coincurve`'s recoverable signature carries the recovery id `v ∈ {0, 1}`; Ethereum's `ecrecover` and the x402 wire want `v ∈ {27, 28}`. The script shifts it — leaving it unshifted surfaces as `ECRecover: invalid signature 'v' value` from the facilitator.

### Real Airwallex rail exercise

This historical exercise combined an API intent with a locally synthesized
signed success event. It did not establish a real payer checkout or automatic
provider delivery. The later [T31 follow-up](roadmap/self-hosted-v1/evidence/T31-followup.md)
records a 403 credential rejection. Use the current merchant/version contract
and a usable processor sandbox account for new certification; the following
recipe is retained only to explain the earlier fixture, not as a current setup
command. Its credential and callback authority predates current personal-session
and versioned-merchant requirements.

The historical fixture used these variables:

```
OXSUM_AIRWALLEX_CLIENT_ID=…
OXSUM_AIRWALLEX_API_KEY=…
OXSUM_AIRWALLEX_API_URL=https://api-demo.airwallex.com       # demo, not prod
OXSUM_AIRWALLEX_CHECKOUT_URL=https://checkout-demo.airwallex.com
OXSUM_AIRWALLEX_WEBHOOK_SECRET=whsec_…
```

The historical fixture transcript (do not copy into an ordinary deployment):

```bash
cargo run -p oxsum-server &

# 1) Open a real intent — the server logs in, calls
#    /pa/payment_intents/create and answers a real clientSecret.
curl -X POST http://127.0.0.1:3000/api/v1/topups/airwallex \
  -H "Authorization: Bearer <org api key>" \
  -H "content-type: application/json" \
  -d '{"idempotencyKey":"awx-sandbox-1","amountMinor":500}'
# → {"data":{"checkoutUrl":"…","clientSecret":"…","depositId":"…","intentId":"int_…"}}

# 2) Simulate the webhook the hosted page would have triggered, signed
#    under the deployment's webhook secret. scripts/airwallex_webhook.py
#    carries the recipe; the deposit flips pending → credited.
WEBHOOK_SECRET=$OXSUM_AIRWALLEX_WEBHOOK_SECRET \
INTENT_ID=<the intent_id from step 1> \
MERCHANT_ORDER_ID=<the depositId> \
AMOUNT_MAJOR=5.00 \
python3 scripts/airwallex_webhook.py
# → 200, and the deposit row flips to credited.
```

Two wire details this exercise surfaced during bring-up (issue #374, fixed by #375/#376):

- `api-demo.airwallex.com` produces TLS 1.3 records rustls cannot decrypt — the rail's HTTP client is capped at `max_tls_version(TLS_1_2)` for this endpoint only; the rest of the workspace stays on 1.3.
- The demo login endpoint requires `Content-Length` even on a bodyless credential POST — without it the answer is `411 Length Required` with an HTML body that decodes as a "response unreadable" failure rather than the real status.

### Hyperswitch sidecar

Use the [isolated pinned test stack](../infra/hyperswitch/README.md), issue #757.
It owns a random Compose project, private generated keys and named PostgreSQL
17/Redis/mail volumes; no database/admin ports are published beyond loopback.
Source, image digests and the migration tool are locked in
`infra/hyperswitch/versions.json`. Do not run the raw Compose file without its
private generated env/project identity.

```bash
./infra/hyperswitch/setup.sh
python3 infra/hyperswitch/stack.py check
python3 infra/hyperswitch/stack.py up
python3 infra/hyperswitch/merchant.py provision
python3 infra/hyperswitch/merchant.py inspect
python3 -m unittest discover -s infra/hyperswitch -p 'test_*.py'
# Pass the exact binary already built by Cargo:
python3 infra/hyperswitch/smoke.py --binary /absolute/path/to/oxsum
python3 infra/hyperswitch/stack.py stop
```

Local addresses: router `127.0.0.1:18080`, SDK `127.0.0.1:19050`, private
Control Center `127.0.0.1:19000`, Mailpit UI `127.0.0.1:8025`, SMTP
`127.0.0.1:1025`. No shared demo login is created. `merchant.json` under ignored
`.runtime/` retains the fresh API/publishable/signing credentials; never print
or commit it. `up` recreates services and preserves their volumes; do not
remove encryption state while retaining the database.

The `paypal_test` connector is a local simulation, not PayPal or Stripe sandbox
certification. The smoke uses an isolated oxsum database and locally signed
callback fixtures, never a real PSP or model. HTTPS browser checkout and
switch-delivered callbacks require the documented reachable public SDK/API/
callback topology. Set both SDK `ENV_BACKEND_URL` and `ENV_SDK_URL`; do not
serve public payers a localhost API or bypass destination/TLS policy. Use
`public_proxy.py` to restrict temporary tunnel paths, and keep administrative
interfaces private. Genuine Stripe sandbox acceptance requires a separately
supplied Stripe test-account credential. See the stack README for exact
configuration, identity persistence and task-only cleanup.

### Solana end-to-end tests

The `oxsum-integrations` `e2e` suite (`crates/integrations/tests/e2e/`,
issue #1152) drives real deposits against a local `solana-test-validator`:
the payer airdrops from the faucet, the suite builds and signs the paying
transactions by hand (the workspace carries no `solana-sdk` dependency — the
wire format is a ~200-line builder in the test), and the production
`SolanaRpcClient` plus `credit_solana_deposit` verify and book them on the
scratch database. Covered: SOL and SPL/USDC happy paths (the SPL case creates
a real mint and ATAs on the validator's built-in Token program), underpay,
overpay, post-expiry arrival, a same-signature replay, and a marker drowned
by noise transfers.

The suite skips cleanly when no validator answers — nothing below is needed
for a regular `cargo nextest run`. To run it for real:

```bash
# 1) Install the agave toolchain once — the prebuilt release asset for your
#    platform under https://github.com/anza-xyz/agave/releases (pinned v4.4.1
#    in CI), e.g.:
#      macOS arm64 : solana-release-aarch64-apple-darwin.tar.bz2
#      Linux x86_64: solana-release-x86_64-unknown-linux-gnu.tar.bz2
#    or via solana-install (https://docs.anza.xyz/cli/install).

# 2) Start the validator:
solana-test-validator --reset --quiet --rpc-port 8899 --faucet-port 9900

# 3) Run only the e2e suite:
OXSUM_SOLANA_E2E_RPC=http://127.0.0.1:8899 \
  cargo nextest run -p oxsum-integrations --test e2e
```

`OXSUM_SOLANA_E2E_RPC` defaults to `http://127.0.0.1:8899`, so the env only
matters for a non-default port. CI runs the same suite in the `solana-e2e`
job (heavy tier: pre-merge on Rust-crate pull requests, post-merge, nightly and dispatch), which installs the
pinned agave release into a cached directory, starts the validator and runs
the archived test binary — the job fails when the validator never comes up
rather than letting the skips pass silently.

## Branch naming

Each branch contains one issue or PR and uses lowercase ASCII in this form:
`<type>/<kebab-case-description>`.

Allowed types are `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `build`, `ci`, and `perf`.
Use `feat/` for a new capability, `fix/` for a bug correction, `docs/` for documentation, `refactor/` for behavior-preserving restructuring, `test/` for tests, `chore/` for maintenance, `build/` for build or dependency work, `ci/` for automation, and `perf/` for performance work.
Use `chore/documentation-standard` for bootstrap work, or `feat/wallet-holds` and `fix/append-lock` for feature branches. Keep issue numbers in the issue and PR title or body, for example `Closes #123`; do not put them in branch names. Do not use uppercase prefixes, underscores, dates, or generic names such as `work` or `update`.
Valid names match `^(feat|fix|docs|refactor|test|chore|build|ci|perf)/(?![0-9]+(?:-|$))[a-z0-9]+(-[a-z0-9]+)*$`. The description cannot start with an all-numeric segment, which prevents issue numbers from being disguised as descriptions.

Once `main` exists, create the worktree and branch together from the latest `main`:

```bash
git worktree add .worktrees/wallet-holds -b feat/wallet-holds
```

## Environment variables

The full list is in `.env.example`; only the tricky ones are explained here.

Copy `.env.example` to `.env` and the server and the tests pick it up automatically (the loader searches the current directory and its parents, so it works from any crate). Real environment variables always win over the file, so exports and CI overrides are never ignored. `.env` is gitignored and must never be committed.

| Variable | Notes |
| --- | --- |
| `DATABASE_URL` | One database contains shared Cala tables in `public` and domain/evidence tables in `oxsum`. Customer identity resolves through scoped mappings. Tests read it too; without it, oxsum's database tests skip automatically |
| `OXSUM_SIGNUP` | Legacy parsed `invite`/`open` value retained for configuration compatibility. It never overrides business policy. Fresh/upgraded installations are invite-only until the initialized owner sets `open` through `/api/v1/business/registration`. |
| `OXSUM_SIGNUP_BONUS_MINOR` | Optional; credits a new organization's wallet starts with, in minor units, default 0. Booked at self-registration as an adjustment carrying "signup bonus" as its reason; an invited account joins an existing organization and is granted nothing |
| `OXSUM_DB_MAX_CONNECTIONS` | Optional; size of the one pool every tenant shares (default 20). Each connection is a PostgreSQL backend process, so this is the process's whole budget rather than a per-tenant allowance. Stay below the database's own `max_connections` (PostgreSQL's default is 100); size it at roughly twice the expected number of concurrent gateway requests, floor 10 — saturation answers 429 `POOL_BUSY` with `Retry-After`, never a 500 |
| `OXSUM_ADDR` | Optional listen address; defaults to `127.0.0.1:3000` |
| `OXSUM_UPSTREAM_BASE_URL`, `OXSUM_UPSTREAM_API_KEY`, `OXSUM_MODELS` | The bootstrap channel for a database that has none, set together or not at all. With none of them a fresh deployment serves the wallet only. `OXSUM_MODELS` is JSON: each model maps to `inputPricePerMillion`, `outputPricePerMillion` and `maxOutputTokens`, in minor units per million tokens. `maxOutputTokens` is the ceiling for a request that asks for none and the freeze is computed from it, so it must be the model's real limit rather than a safe guess. A malformed value, or a base URL that is not an http(s) URL, refuses to boot rather than serving a price it had to guess |
| `OXSUM_SECRET_KEY` | 32 bytes, base64, sealing the upstream credentials stored in `oxsum.channel_credentials` (a channel's key pool, issue #444) and the webhook signing secrets in `oxsum.webhook_endpoints` (AES-256-GCM). Required as soon as a channel exists — including one seeded from the environment, which is why setting `OXSUM_MODELS` means setting this too — and for the webhook sender to run at all: without it `POST /api/v1/webhooks` is refused and no worker is spawned. The server refuses to start when it cannot open a stored credential, rather than failing a request that has already been relayed. Generate one with `openssl rand -base64 32`. Losing it means re-entering every upstream credential and rotating every webhook secret |
| `OXSUM_HEAD_SIGNING_KEY` | Optional; 32 bytes, base64, the seed of the Ed25519 key the operator signs tree heads and price-catalog checkpoints with (`openssl rand -base64 32` generates one). Unset means signed `/api/v1/log` endpoints answer 503; authenticated `/api/v1/log/identity` still returns the actual origin and proof bundles carry no `price` link; the wallet is served without them. A bad value refuses to boot. Rotating it is restarting with a new seed — heads and price checkpoints are signed on demand, so nothing is stored to migrate; old signatures stop verifying, which is what a rotation means |
| `OXSUM_WITNESS_URLS` | Optional; comma-separated base URLs of external C2SP `tlog-witness` endpoints the hourly `witness-checkpoints` job publishes each organization's signed head to (`/add-checkpoint`; issue #231). Requires `OXSUM_HEAD_SIGNING_KEY` — the pass only schedules when both exist. The cosigned notes land in `oxsum.witness_cosignatures` and are served at `GET /api/v1/log/checkpoint`; unset means no anchoring and the endpoint answers `data: null` |
| `OXSUM_WITNESS_KEYS` | Optional; the deployment's pinned witness keyset, a JSON array of `{"url","keyName","publicKey","keyHash"}` — one entry per `OXSUM_WITNESS_URLS` witness, where `keyHash` is the cosignature/v1 selector `SHA-256(keyName ‖ '\n' ‖ 0x04 ‖ publicKey)`'s first four bytes (issue #259). Served on `GET /api/v1/log/checkpoint` as `witnessKeys` so a reader can verify each cosignature line itself. A `url` that is not in `OXSUM_WITNESS_URLS`, a bad key name, a non-Ed25519 `publicKey`, or a `keyHash` that does not match the recomputed selector refuses to boot. Unset serves `witnessKeys: []`; a verifier holding its own pinset can still check the notes |
| `OXSUM_WITNESS_SIGNING_KEY` | Optional; 32 bytes, base64, the seed of the Ed25519 key this deployment's own tlog-witness cosigns foreign checkpoints under at `POST /add-checkpoint` (issue #260). Set together with `OXSUM_WITNESS_TRUST`, a subset is a startup error; unset means `/add-checkpoint` is not mounted and answers 404 like every unknown path |
| `OXSUM_WITNESS_KEY_NAME` | Optional; the name this witness's `cosignature/v1` lines carry, default `oxsum/witness` — the name a submitter's verify step looks the key up by. Only meaningful with `OXSUM_WITNESS_SIGNING_KEY` |
| `OXSUM_WITNESS_TRUST` | Required once `OXSUM_WITNESS_SIGNING_KEY` is set; comma-separated `origin=size:root_b64` pins — every foreign log this witness vouches for and the head it starts from, learned out of band from that log's operator. There is no trust-on-first-use: a submission for an unpinned origin is a 404, and a witness that accepted whatever arrived first could already be signing a fork. Pinning `size=0` onboards a brand-new log deliberately — the first non-empty head it is offered is taken on trust (every log extends the empty tree, so nothing earlier is provable) and from then on it is a real witness. A restart re-pinning a root the stored head contradicts at the same size refuses to boot rather than roll back onto a fork |
| `OXSUM_ADMIN_TOKEN` | Optional; the platform admin's token for `/api/v1/admin`, at least 16 characters. It is not an API key: it changes channels and prices and belongs to whoever deploys oxsum. Unset means no admin surface (the routes answer 401). Compared in constant time, so a long random value is the right one; rotate it by restarting with a new value |
| `OXSUM_UPSTREAM_NAME` | Optional; the bootstrap channel's name, reported as `owned_by` in `GET /v1/models`. Defaults to `upstream` |
| `OXSUM_HOLD_TIMEOUT` | Optional; how long a gateway hold may sit unsettled before the background sweeper releases it at 0 with settlement kind `swept` (recorded as an anomaly). A number of seconds with an optional `s`/`m`/`h` suffix; defaults to `30m`. Validated at startup: it must parse and be at least 60s. It must exceed the longest possible single request — anything older is abandoned by definition, so a hold that is old but whose request is still streaming cannot exist under a correct configuration. The sweeper passes every 60s |
| `OXSUM_SESSION_COOKIE_SECURE` | Optional; whether the session cookie carries the `Secure` attribute: `true` or `false`, default `false`. A deployment behind TLS must set it to `true`, or browsers will not send the cookie back over https; `false` is what makes local http development work. Anything else refuses to start |
| `OXSUM_RATE_LIMIT_BACKEND` | Optional; where a key's `requestsPerMinute` window is counted (issue #498): `memory` (the default) keeps it in the process — all a single binary needs; `postgres` counts it in `oxsum.rate_windows` so several instances behind a load balancer share one window instead of each admitting the full cap. Anything else refuses to start |
| `OXSUM_SMTP_URL` | Optional; the lettre connection string for outbound mail — `smtps://user:pass@host` for implicit TLS, `smtp://user:pass@host` for STARTTLS-when-offered. The credentials live in the URL, so keep it out of logs the way `OXSUM_SECRET_KEY` is kept |
| `OXSUM_MAIL_FROM` | Optional; the `From:` mailbox of the verification and reset mails, e.g. `oxsum <noreply@example.com>` |
| `OXSUM_PUBLIC_URL` | Optional on its own, required by the mailer and OAuth client; the deployment's public base URL the mailed links, the OAuth callback and the device grant's `verificationUri` are built on, e.g. `https://wallet.example.com` — no trailing path |
| `OXSUM_GITHUB_CLIENT_ID` | Optional; the GitHub OAuth app's client id — set together with `OXSUM_GITHUB_CLIENT_SECRET` and `OXSUM_PUBLIC_URL`. The callback the GitHub app registers is `<public-url>/api/v1/auth/oauth/github/callback` |
| `OXSUM_GITHUB_CLIENT_SECRET` | Optional; the OAuth app's client secret — keep it out of logs the way `OXSUM_SECRET_KEY` is kept |
| `OXSUM_GITHUB_WEB_URL` | Tests only; the provider's web origin the authorize redirect and token exchange go to, default `https://github.com` — a stub stands there |
| `OXSUM_GITHUB_API_URL` | Tests only; the provider's API origin, default `https://api.github.com` |
| `OXSUM_OIDC_PROVIDERS` | Optional; the enterprise IdPs the login federates to (issue #504) — a JSON array `[{"name","issuer","clientId","clientSecret"}]`, one object per provider (`name` is the route segment: the login runs at `/api/v1/auth/oauth/oidc:{name}` and its callback registers as `<public-url>/api/v1/auth/oauth/oidc:{name}/callback`). Non-empty requires `OXSUM_PUBLIC_URL`; malformed JSON or a missing field refuses to boot. Unset or `[]`, no IdP buttons draw and the routes 404 |
| `OXSUM_TURNSTILE_SITE_KEY` | Optional; the Cloudflare Turnstile site key the register page hands the widget — set together with `OXSUM_TURNSTILE_SECRET_KEY`, a subset is a startup error. Public by design: `auth/methods` publishes it |
| `OXSUM_TURNSTILE_SECRET_KEY` | Optional; the secret `siteverify` authenticates with — keep it out of logs the way `OXSUM_SECRET_KEY` is kept |
| `OXSUM_TURNSTILE_VERIFY_URL` | Tests only; the siteverify endpoint, default `https://challenges.cloudflare.com/turnstile/v0/siteverify` — a stub stands there |
| `OXSUM_BUSINESS_NAME` | Optional unsaved seller-name default. An initialized business uses its accepted setup name; an explicitly saved Business profile overrides all branding variables. At most 80 characters; unset defaults to `oxsum` |
| `OXSUM_BRAND_LOGO_URL` | Optional unsaved logo default; absolute HTTP(S), no user info or controls, at most 2048 bytes. A saved profile (including null) takes precedence. No ledger/proof effect |
| `OXSUM_BRAND_ACCENT_COLOR` | Optional unsaved `#rrggbb` accent default; a saved profile takes precedence. The portal maps it onto the `primary` design token — the action hue the whole component layer follows. A malformed value refuses to boot rather than breaking a CSS custom property on every page; unset keeps the palette's stock accent |
| `OXSUM_STRIPE_SECRET_KEY` | Optional; the Stripe API key the checkout-session POST authenticates with (`sk_live_…`/`sk_test_…`) — set together with `OXSUM_STRIPE_WEBHOOK_SECRET` and `OXSUM_PUBLIC_URL`, a subset is a startup error. Unset, the rail is absent: `POST /api/v1/topups/stripe` answers 503 and `/api/v1/webhooks/stripe` 404. Keep it out of logs the way `OXSUM_SECRET_KEY` is kept |
| `OXSUM_STRIPE_WEBHOOK_SECRET` | Optional; the `whsec_…` secret that verifies the `Stripe-Signature` header on `POST /api/v1/webhooks/stripe` — the endpoint Stripe's dashboard registers is `<public-url>/api/v1/webhooks/stripe` |
| `OXSUM_STRIPE_API_URL` | Tests only; the Stripe API origin the checkout-session POST goes to, default `https://api.stripe.com` — `crates/server/tests/server/stripe.rs` stands a stub there |
| `OXSUM_AIRWALLEX_CLIENT_ID` + `OXSUM_AIRWALLEX_API_KEY` + `OXSUM_AIRWALLEX_WEBHOOK_SECRET` | Optional as a set with `OXSUM_PUBLIC_URL`; all four or none — a subset is a startup error (issue #285). The web-app Developer key pair is exchanged for a short-lived bearer token at `/api/v1/authentication/login` when `POST /api/v1/topups/airwallex` creates a PaymentIntent; the webhook secret verifies the `x-signature` header (hex HMAC-SHA256 of `x-timestamp + body`) on `POST /api/v1/webhooks/airwallex` — the endpoint Airwallex's web app registers is `<public-url>/api/v1/webhooks/airwallex`. Unset, the rail is absent: the intent answers 503, the webhook 404. Keep the secrets out of logs the way `OXSUM_SECRET_KEY` is kept |
| `OXSUM_AIRWALLEX_API_URL`, `OXSUM_AIRWALLEX_CHECKOUT_URL` | Tests only; the API and hosted-payment-page origins the intent POST and browser redirect go to, defaults `https://api.airwallex.com` and `https://checkout.airwallex.com` — `crates/server/tests/server/airwallex.rs` stands a stub there |
| `OXSUM_HYPERSWITCH_API_KEY` + `OXSUM_HYPERSWITCH_WEBHOOK_SECRET` + `OXSUM_HYPERSWITCH_PUBLISHABLE_KEY` | Optional as a set with `OXSUM_PUBLIC_URL`; all four or none — a subset is a startup error (issue #319). The API key authenticates `POST /payments` when `POST /api/v1/topups/hyperswitch` opens a deposit; the webhook secret is the business profile's `payment_response_hash_key`, verifying `X-Webhook-Signature-512` (hex HMAC-SHA512 over the raw body) on `/api/v1/webhooks/hyperswitch`; the publishable key is what the browser SDK initializes with. Unset, the rail is absent: the intent answers 503, the webhook 404. Keep the first two out of logs the way `OXSUM_SECRET_KEY` is kept |
| `OXSUM_HYPERSWITCH_BASE_URL` | The switch origin, default `https://sandbox.hyperswitch.io`; a self-hosted deployment points it at its own app server and `crates/server/tests/server/hyperswitch.rs` stands a stub there |
| `OXSUM_HYPERSWITCH_SDK_URL` | The `HyperLoader.js` origin the top-up page mounts Unified Checkout from (issue #320), default `https://beta.hyperswitch.io/v1` — the hosted sandbox's SDK bundle. A self-hosted deployment points it at its hyperswitch-web service (`http://localhost:9050` for the local sidecar). It travels to the browser in the intent's `sdkUrl` |
| `OXSUM_<RAIL>_MERCHANT_ACCOUNT_ID` + `OXSUM_<RAIL>_MERCHANT_MODE` | Optional; both together or neither, per rail (`STRIPE`, `AIRWALLEX`, `HYPERSWITCH`) — and each requires that rail's own credential set to be present (issue #649). Setting them bootstraps one explicit merchant under the business on first start, attributes existing single-rail deposits to it, and routes the rail's checkout plus its `/api/v1/webhooks/<rail>` callback through the scoped intake; it runs once per rail and is never overwritten by later environment drift. `ACCOUNT_ID` is the provider account (Stripe `acct_…`, Airwallex/Hyperswitch merchant id); `MODE` is `test` or `live`. Without it the rail keeps its unscoped legacy behavior but cannot open merchant-bound payments |
| `OXSUM_<RAIL>_MERCHANT_DESTINATION_POLICY` | Optional; a `ProviderDestinationPolicy` JSON object (e.g. `{"network":"internal","allowedIps":[…]}`) scoping where the bootstrapped merchant's provider calls may go — the public default applies when unset |
| `OXSUM_X402_FACILITATOR_URL` + `OXSUM_X402_NETWORK` + `OXSUM_X402_ASSET` + `OXSUM_X402_PAY_TO` | Optional as a set; all four or none (a subset is a startup error). The real x402 rail (issue #282): `POST /api/v1/topups/x402` delegates verify/settle to an x402-rs facilitator sidecar (`OXSUM_X402_FACILITATOR_URL`, e.g. `http://localhost:8080` or the hosted `https://facilitator.x402.rs`) over its V1 HTTP API. `NETWORK` is the V1 chain name (`base-sepolia` for tests, `base` for production), `ASSET` the accepted token contract (USDC on base-sepolia: `0x036CbD53842c5426634e7929541eC2318f3dCF7e`), `PAY_TO` the deployment's receiving address. The settle answer's chain hash lands on `deposits.facilitator_tx_hash` |
| `OXSUM_X402_VERIFYING_KEY` | Optional; the hex Ed25519 public key the x402 stand-in rail pins as its trusted payer (issue #264) — the test-scheme fallback read only when the facilitator set is entirely absent. Unset both, the rail is absent and the endpoint answers 503; a malformed value is a startup error. The stand-in is documented in docs/decisions.md |
| `OXSUM_SOLANA_RPC_URLS` (or `OXSUM_SOLANA_RPC_URL`) + `OXSUM_SOLANA_PAY_TO` | Optional as a set; both or none — a subset is a startup error (issues #1117, #1140). `RPC_URLS` is the comma-separated JSON-RPC endpoint pool the client fails over across (issue #1145 — a mainnet deployment lists its authenticated providers; `RPC_URL` stays as the single-endpoint spelling and also splits commas), `PAY_TO` the deployment's receiving address (one vault receives every asset) |
| `OXSUM_SOLANA_RPC_AUTH_HEADER` | Optional; a verbatim `Name: value` header applied to every endpoint's calls — for a provider that cannot carry its credential in the URL (Helius and Triton both can). Unset sends no extra header (issue #1145) |
| `OXSUM_SOLANA_CLUSTER` | Optional; `mainnet-beta`, `devnet` or `testnet` — the network the rail pays on, answered on the open intent so a Solana Pay URL pins `cluster=` and the pay button refuses a mismatched browser endpoint (issue #1181 — Solana addresses are identical across clusters). Unset, the boot derives it from the endpoints' shape (devnet/testnet URLs and localhost-style validators are non-mainnet; everything else mainnet). A declared value that disagrees with the endpoints is a startup error, and a mixed endpoint pool is refused outright |
| `OXSUM_SOLANA_RATE_MICRO` | The locked minor-credits per whole *volatile* asset (SOL) intents quote — required under the legacy `SPL_TOKEN_MINT` form (its one asset locks statically) and beside a `sol` whitelist entry only behind `OXSUM_SOLANA_DEVNET_STATIC_RATE=1`. Set beside a `sol` whitelist entry without the flag, it is a startup error, never a silent static fallback; USD-pegged assets lock the fixed parity and never read it (issue #1139) |
| `OXSUM_SOLANA_DEVNET_STATIC_RATE` | Optional; `1`/`true` opts a `sol` whitelist entry into the static `OXSUM_SOLANA_RATE_MICRO` figure — a devnet/test knob only. Unset, a `sol` intent is oracle-priced at open |
| `OXSUM_SOLANA_PYTH_URL` | Optional; the Pyth Hermes endpoint a `sol` open samples (issue #1139), default `https://hermes.pyth.network` |
| `OXSUM_SOLANA_PYTH_FEED_ID` | Optional; the price feed the open asks Hermes for, default the `Crypto.SOL/USD` feed id `0xef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d` |
| `OXSUM_SOLANA_PYTH_MAX_AGE_SECS` | Optional; the oldest a quote's `publish_time` may be and still price an intent, default 60 — a staler quote refuses the open |
| `OXSUM_SOLANA_PYTH_MAX_CONF_RATIO` | Optional; the widest `conf/price` a quote may carry, default `0.01` (1%) — a wider-confidence quote refuses the open |
| `OXSUM_SOLANA_ASSETS` | Optional; the mint whitelist (issue #1140): comma-separated, display-ordered lowercase keys the open request's `asset` names — `sol` plus SPL keys like `usdc` (`usdt` only behind `OXSUM_SOLANA_USDT_ENABLED`, issue #1151). Every non-`sol` key needs `OXSUM_SOLANA_MINT_<KEY>`; the boot reads each mint's decimals on-chain, requires the classic SPL Token program as its owner and the initialized 82-byte mint layout, and refuses a Token-2022 mint or any other owner. Unset, the legacy `SPL_TOKEN_MINT`/`DECIMALS` single-mint form still parses |
| `OXSUM_SOLANA_MINT_<KEY>` | Required per non-`sol` `ASSETS` entry — the SPL mint that asset pays |
| `OXSUM_SOLANA_USDT_ENABLED` | Optional; `1`/`true` admits the `usdt` whitelist key (issue #1151) — unset/`0`/`false` is off and any USDT config (a `usdt` `ASSETS` entry or `OXSUM_SOLANA_MINT_USDT` set at all) is a startup error naming the flag. Enabled, `MINT_USDT` without `usdt` on `ASSETS` is the other half-config refusal |
| `OXSUM_SOLANA_DEFAULT_ASSET` | Optional; the whitelist key an `asset`-less open resolves — unset, the first SPL entry wins (`usdc` recommended on mainnet), else `sol`. Must name an `ASSETS` entry |
| `OXSUM_SOLANA_SPL_TOKEN_MINT` | Optional legacy single-asset form; the SPL mint a top-up must pay when `ASSETS` is unset — requires `OXSUM_SOLANA_DECIMALS` beside it, and the boot cross-checks the figure on-chain. Unset (and no `ASSETS`), the rail expects native SOL, locked at `RATE_MICRO` |
| `OXSUM_SOLANA_DECIMALS` | Required beside the legacy `SPL_TOKEN_MINT`; ignored under `ASSETS`, where each mint's own on-chain decimals are authoritative |
| `OXSUM_SOLANA_COMMITMENT` | Optional; `finalized` (default) or `confirmed` — what `find_reference`/`validate_transfer` ask the RPC for |
| `OXSUM_SOLANA_INTENT_TTL_SECS` | Optional; seconds a `pending` intent stays payable before the poll expires it, default 900 (15 minutes) |
| `OXSUM_SOLANA_MIN_MINOR` + `OXSUM_SOLANA_MAX_MINOR` | Optional; the credit amount a single intent may open, default `1` / unbounded (issue #1130) — the fat-finger bound on the rail's open surface |
| `OXSUM_SOLANA_OPENS_PER_MINUTE` | Optional; how many intents one organization may open per minute, default `0` — unbounded (issue #1130) — the intent-spam throttle |
| `OXSUM_SOLANA_MULTISIG_ACCOUNT` | Custody pin (issue #1143); the Squads v4 multisig *account* whose `vault index 0` PDA `PAY_TO` must equal — a mismatch is a startup error. **Required on a mainnet-shaped endpoint** (issue #1189): unset refuses the boot unless `OXSUM_SOLANA_ALLOW_HOT_WALLET` opts out; devnet/testnet/localhost keep it optional, booting with a loud hot-wallet warning. The derivation is offline (no on-chain introspection — it proves `PAY_TO` is the vault-0 PDA, not the signers); see docs/self-hosted-solana-multisig.md |
| `OXSUM_SOLANA_ALLOW_HOT_WALLET` | Optional; `1`/`true` is the explicit opt-out that lets a mainnet-shaped endpoint boot without `OXSUM_SOLANA_MULTISIG_ACCOUNT` (issue #1189) — unset/`0`/`false` is off, anything else a startup error. The boot then warns loudly that `PAY_TO` is an unverified hot wallet holding real funds. Meaningful only beside a configured rail |
| `OXSUM_SOLANA_SANCTIONS_ENABLED` | `1`/`true` turns the pre-credit payer screen on (issue #1144) — the local OFAC SDN Solana list always, the Chainalysis leg when `SANCTIONS_API_KEY` is set. A hit parks the deposit `flagged` (never credited, never auto-refunded — the operator queue at `GET /api/v1/admin/deposits/solana/flagged`; `POST /api/v1/admin/solana/{depositId}/screening-clear` is the manual review-then-credit, `refund` the pull-payment unwind, issue #1184); a screening source that cannot answer leaves the row `pending` to retry, never a silent clear. The same screen gates `refund-approve` on the customer's `refundAddress` — a flagged or unreachable verdict refuses the approval. **Required on a mainnet-shaped endpoint** (issue #1179): unset is a startup error — set `1` (recommended) or `0` to run unscreened by explicit, warned choice. Devnet/testnet/localhost keep the off default |
| `OXSUM_SOLANA_SANCTIONS_API_KEY` | Optional; the Chainalysis free sanctions API key (public signup — go.chainalysis.com/crypto-sanctions-screening.html). Adds API coverage on top of the local list; unset screens local-only |
| `OXSUM_SOLANA_SDN_LIST_PATH` | Optional; a refreshed or extended SDN Solana list file — one base58 address per line, `#` comments — layered over the list embedded at `crates/integrations/data/ofac-solana-sdn.txt`. An unreadable path is a startup error, and so is a combined list of zero addresses beside no `SANCTIONS_API_KEY` when screening is enabled (issue #1176 — never a silently empty floor); a zero-entry list *with* a key boots on a loud warn, screening fully API-dependent |
| `VITE_SOLANA_RPC_URL` | Optional frontend build-time variable (issue #1147 — a `VITE_*` Vite env, not an `OXSUM_*` server one; read by `web/` at `npm run build`, never by the binary). The JSON-RPC endpoint the dashboard's wallet-adapter "pay" button submits the signed transfer through; unset defaults to `https://api.mainnet-beta.solana.com` for a `mainnet-beta` intent only (issue #1181 — a devnet/testnet intent refuses the send and the Solana Pay QR, whose `cluster=` carries the right network, stays the path). Point it at the deployment's own provider for an authenticated or devnet loop — an endpoint whose shape disagrees with the intent's `cluster` refuses to send rather than move money on the wrong network; it only ever carries the customer's signed transaction, the rail's `OXSUM_SOLANA_RPC_URLS` pool stays the authoritative verification path |
| `OXSUM_E2E_UPSTREAM_BASE_URL`, `OXSUM_E2E_UPSTREAM_API_KEY`, `OXSUM_E2E_MODEL` | Legacy opt-in test inputs; never enable the unbounded test with live credentials for N14. The bounded runner reads only `OXSUM_E2E_UPSTREAM_API_KEY` from an explicitly supplied private ignored file, without importing any other setting. See docs/provider-smoke.md |
| `OXSUM_UPSTREAM_PRICE_SYNC` | Optional; `true` schedules the daily `sync-upstream-prices` job that probes each channel's `GET {baseUrl}/api/v1/pricing` and opens upstream-price-drift rows where the stored `upstream` rates disagree (issue #222). The job also needs `OXSUM_SECRET_KEY` to unseal channel credentials — it is only enqueued when both exist. Default unset: the job never runs, and channels pointing at non-oxsum upstreams are better left unprobed anyway — only an oxsum-compatible catalog answers that path |
| `OXSUM_UPSTREAM_BILL_SYNC` | Optional; `true` schedules the daily `upstream-bill-sync` job that pulls each channel's provider-billed cost for the day just closed and records it beside the day's summed `upstream_cost_minor` in `oxsum.upstream_bills`, flagging drift over the alert threshold as `anomaly.detected` (issue #283). The job also needs `OXSUM_SECRET_KEY` to unseal each channel's `bill_key_sealed` — the admin billing credential an admin channel write attaches with `billKey` — and is only enqueued when both exist. Enabling it without the sealing key is a startup error, the same shape `OXSUM_UPSTREAM_PRICE_SYNC` takes. Default unset: the job never runs and `providerBilledMinor` on the margin view stays null |
| `OXSUM_RETENTION_PROVIDER_RAW_DAYS` | Optional; days a usage row keeps `usage_details.provider_raw` before the daily `retention` job nulls it — the privacy window, since the raw payload may carry prompt fragments. Default 7; the normalized columns are kept forever |
| `OXSUM_RETENTION_DELIVERIES_DAYS` | Optional; days a delivered or failed `webhook_deliveries` row — or a `solana_webhook_deliveries` inbound dedup row — is kept. Default 30 |
| `OXSUM_RETENTION_JOBS_DAYS` | Optional; days a finished `oxsum.jobs` row is kept — `dead` rows included, so the window is also how long `jobs_dead` drift evidence survives. Default 90 |
| `OXSUM_RETENTION_REQUEST_LOG_DAYS` | Optional; days a `oxsum.request_log` row is kept before the daily `retention` job deletes it (issue #505). Default 30. The ledger entries the rows point at are untouched — only the operational search surface ages out |
| `OXSUM_EVIDENCE_UPSTREAM_COST` | Optional; `true` or `false`, default `false` (issue #616). Whether minted evidence bundles carry the platform's upstream-cost figures — a usage artifact's `upstreamCostMinor`/`real_attempt` is the platform's own supplier spend, not the customer's bill, so the default export redacts it. The customer-charged `chargedMinor` and each row's `costBasis` spelling always export; `scope.upstreamCostIncluded` in the bundle records which case the mint ran under |
| `RUST_LOG` | Optional `tracing-subscriber` filter; defaults to `info` — applies to exported traces too when `OXSUM_OTLP_ENDPOINT` is set |
| `OXSUM_OTLP_ENDPOINT` | Optional; the OTLP collector's HTTP endpoint, e.g. `http://localhost:4318` — the exporter appends `/v1/traces` (issue #224). Unset, tracing stays strictly local. Spans carry only the `gen_ai.*` semantic-convention vocabulary — operation, system, model, token counts — never a request id, organization, or key |
| `OXSUM_DISPLAY_CURRENCY` | Optional; the deployment-wide display unit an organization without its own setting renders credits in — ISO 4217, e.g. `USD`. Set together with `OXSUM_DISPLAY_RATE_PER_CREDIT`, a subset is a startup error. An organization's own `PATCH /api/v1/org` setting wins over this default (issue #257) |
| `OXSUM_DISPLAY_RATE_PER_CREDIT` | Optional; the decimal literal one credit displays as in `OXSUM_DISPLAY_CURRENCY`, e.g. `0.0014`. Stored and wired as text — money never goes through a float |
| `OXSUM_DISPLAY_DECIMALS` | Optional; how many decimals the fiat rendering rounds half-up to (0–6). Default 2 |
| `OXSUM_RAILS` | Optional operator declaration (issue #619); comma-separated deposit rails the deployment intends — `stripe`, `airwallex`, `hyperswitch`, `creem`, `dodo`, `epay`, `nowpayments`, `x402`, `solana`, `crypto-evm`. Set and the boot refuses either half of a mismatch: a listed rail whose `OXSUM_<RAIL>_*` set is incomplete, or a configured rail the list omits. Unset declares nothing |
| `OXSUM_SOLANA_SIMPLE_MODE` | Optional; `1`/`true` turns on one-flag Solana USDC setup: with `OXSUM_SOLANA_RPC_URLS` and `OXSUM_SOLANA_PAY_TO`, defaults `ASSETS=usdc` (canonical Circle USDC mint), `DEFAULT_ASSET=usdc`, `COMMITMENT=finalized`, and embedded OFAC SDN screening on mainnet without requiring `OXSUM_SOLANA_RATE_MICRO` |
| `OXSUM_EVM_XPUB` | Direct non-custodial EVM rail (`crypto-evm`) watch-only BIP-32 `xpub`/`tpub` for `0/{index}` address derivation (`xprv`/`tprv` private extended keys are refused at startup). Pair with `OXSUM_EVM_CHAINS`, `OXSUM_EVM_ASSETS`, `OXSUM_EVM_RPC_URLS_<CHAIN>`, `OXSUM_EVM_MIN_CONFIRMATIONS_<CHAIN>`, and `OXSUM_EVM_SANCTIONS_ENABLED` (required `=1` or explicit `=0` on mainnet) |
| `OXSUM_NOWPAYMENTS_API_KEY`, `OXSUM_NOWPAYMENTS_IPN_SECRET`, `OXSUM_NOWPAYMENTS_API_URL`, `OXSUM_NOWPAYMENTS_PAY_CURRENCIES` | Optional NOWPayments multi-chain hosted invoice + sorted-JSON HMAC-SHA512 IPN configuration (requires `OXSUM_PUBLIC_URL`; pair with `OXSUM_NOWPAYMENTS_MERCHANT_ACCOUNT_ID` and `OXSUM_NOWPAYMENTS_MERCHANT_MODE` for boot-time merchant bootstrap) |
| `OXSUM_CREEM_API_KEY`, `OXSUM_CREEM_WEBHOOK_SECRET`, `OXSUM_CREEM_API_URL`, `OXSUM_CREEM_PRODUCT_ID` | Optional Creem Merchant-of-Record rail configuration (requires `OXSUM_PUBLIC_URL`; pair with `OXSUM_CREEM_MERCHANT_ACCOUNT_ID` and `OXSUM_CREEM_MERCHANT_MODE` for boot-time merchant bootstrap; `defaultProductId` stored in `railOptions`) |
| `OXSUM_DODO_API_KEY`, `OXSUM_DODO_WEBHOOK_SECRET`, `OXSUM_DODO_API_URL`, `OXSUM_DODO_PRODUCT_ID` | Optional Dodo Payments Merchant-of-Record rail configuration (requires `OXSUM_PUBLIC_URL`; pair with `OXSUM_DODO_MERCHANT_ACCOUNT_ID` and `OXSUM_DODO_MERCHANT_MODE` for boot-time merchant bootstrap; `defaultProductId` stored in `railOptions`) |
| `OXSUM_EPAY_BASE_URL`, `OXSUM_EPAY_PID`, `OXSUM_EPAY_KEY`, `OXSUM_EPAY_SUBMIT_MODE`, `OXSUM_EPAY_VERIFY_BY_QUERY`, `OXSUM_EPAY_ALLOWED_CHANNELS` | Optional EPay (`mapi`/`submit`) rail configuration (requires `OXSUM_PUBLIC_URL`; pair with `OXSUM_EPAY_MERCHANT_ACCOUNT_ID` and `OXSUM_EPAY_MERCHANT_MODE` for boot-time merchant bootstrap; `verifyByQuery` defaults to `true`) |
| `OXSUM_CUSTOMER_SELF_REGISTER` | Optional operator declaration (issue #619); `true`/`1` requires the mailer set — a deployment that could never send verification mail refuses to boot. Unset or `false` declares nothing; the business's registration policy is what opens signup |
| `OXSUM_DEMO_SEED` | Optional; `true`/`1` is the explicit opt-in `oxsum seed` requires (issue #619). Unset, the subcommand refuses — a fresh deployment never carries demo data. The seed still refuses a database that already holds organizations |
| `OXSUM_PRICING_PRESET_URL` | Optional; allowlisted HTTP(S) JSON feed URL fetched by `POST /api/v1/business/pricing-presets/fetch` for read-only diff previews against built-in official model pricing presets. Subject to `ProviderHttp` SSRF checks; unset answers 503 |
| `OXSUM_GATEWAY_PUBLIC_URL` | Optional; explicit HTTP(S) public gateway origin advertised by `GET /api/v1/gateway/connect-info` (falls back to `OXSUM_PUBLIC_URL` or request Host header) |

#### A witness sidecar beside the deployment

A witness process uses its own database and `OXSUM_WITNESS_SIGNING_KEY`,
listens on its own address and accepts `POST /add-checkpoint`.
`OXSUM_WITNESS_TRUST` pins expected ledger origins and initial heads; `size=0`
explicitly trusts the first received head. The deployment uses
`OXSUM_WITNESS_URLS` and `OXSUM_WITNESS_KEYS` to publish and check cosignatures.

Running a second process on the same operator's host exercises the protocol and
continuity checks. It does not establish organizational independence. Customers
must choose independently trusted witness keys if they need that corroboration;
no current public-demo witness deployment is certified by this guide.

Either SMTP setting requires the complete mailer trio; a public URL alone is also used by setup links and does not enable mail. A half-configured mailer refuses to boot. Unset, the deployment sends no email — registration answers `verificationSent: false`, forgot-password still answers its indistinguishable 200, and `POST /api/v1/auth/verify/request` alone reports the absence with 503. The GitHub OAuth pair follows the same rule — a client id or secret without `OXSUM_PUBLIC_URL` refuses to boot, and unset the login page draws no GitHub button and the OAuth endpoints answer 404. So does the Stripe trio (`OXSUM_STRIPE_SECRET_KEY`, `OXSUM_STRIPE_WEBHOOK_SECRET`, `OXSUM_PUBLIC_URL`): a subset refuses to boot, and unset, the intent endpoint 503s and the inbound webhook 404s.

A deployment's channels and their prices live in the database, and the environment only seeds a
database that has none. Prices are append-only versions: `POST /api/v1/admin/channels/{name}/prices`
adds one, the version in force when a request starts is the one that prices it, and the settlement
names that version, so an old bill stays checkable however often the price changes. To try the loop
against a real provider, set the variables below and point an OpenAI SDK at
`http://127.0.0.1:3000/v1`:

```bash
OXSUM_UPSTREAM_BASE_URL=https://api.deepseek.com/v1 \
  OXSUM_UPSTREAM_API_KEY=sk-... \
  OXSUM_SECRET_KEY="$(openssl rand -base64 32)" \
  OXSUM_ADMIN_TOKEN="$(openssl rand -hex 24)" \
  OXSUM_MODELS='{"deepseek-chat":{"inputPricePerMillion":270000,"outputPricePerMillion":1100000,"maxOutputTokens":8192}}' \
  cargo run -p oxsum-server
```

Then a price change is one call, and it lands on later requests only:

```bash
curl -X POST http://127.0.0.1:3000/api/v1/admin/channels/upstream/prices \
  -H "authorization: Bearer $OXSUM_ADMIN_TOKEN" -H 'content-type: application/json' \
  -d '{"model":"deepseek-chat","inputPricePerMillion":280000,"outputPricePerMillion":1200000,"maxOutputTokens":8192}'
```

The gateway's own tests need no provider and no network: `crates/server/tests/server/gateway.rs` starts a
scripted upstream on a free port inside the test process and selects its answer by model name, so a
refusal, a 200 that is not JSON and a stream that never finishes are all ordinary cases; the
failover tests stand a second upstream beside the first and script the attempts each took. They still
need `DATABASE_URL`, because every turn freezes and settles real credit. Each test world gives its
channel and models a random suffix: a shared model name would otherwise make two worlds' routes
candidates for the same request, which is failover working.

There is no shared API token any more: every request carries an organization's API key, created
by registration or by `POST /api/v1/org/keys`. The plaintext secret is returned exactly once.

The process's own telemetry is scraped at `GET /metrics` (Prometheus exposition format), gated
by the same `OXSUM_ADMIN_TOKEN` as the admin surface — a scrape config carries it as
`bearer_token`. HTTP request counts and durations by route, the gateway's holds, settlements,
charges and tokens, upstream response latency, rate-limit and idempotency outcomes, the
sweeper's releases and dead-letter transitions, and scrape-time gauges for open and
dead-lettered holds and the connection pool are all under the `oxsum_` prefix:

```bash
curl -H "authorization: Bearer $OXSUM_ADMIN_TOKEN" http://127.0.0.1:3000/metrics
```

Traces can leave the process too: with `OXSUM_OTLP_ENDPOINT` set, every gateway turn is
exported to that OTLP/HTTP collector as a `gen_ai.turn` span carrying the GenAI semantic
conventions — `gen_ai.operation.name` (`chat`/`embeddings`/`rerank`), `gen_ai.system`
(`openai`/`anthropic`), `gen_ai.request.model`, and `gen_ai.usage.input_tokens` /
`gen_ai.usage.output_tokens` filled in once settlement knows them. Two span events mark
the phase boundaries — `hold taken` (`oxsum.hold.freeze_minor`) when the ledger hold
lands, `settle written` (`oxsum.charged_minor`, `settlement.kind`) when the write
returns — so the span's own start and end bracket admission, the relay, and the settle
without a child span. The span is batched and shipped on the application's own tokio
runtime, and `RUST_LOG`'s env filter applies to it the same way it applies to logs.
Point a collector at it:

```bash
OXSUM_OTLP_ENDPOINT=http://localhost:4318 cargo run -p oxsum-server
```

The exporter is also a compile-time opt-out: `oxsum-server`'s default `otlp`
feature carries the whole opentelemetry tree, so a deployment that never runs
a collector can build `--no-default-features` and drop it. That binary's
`telemetry::init` installs fmt exactly the same and warns once when
`OXSUM_OTLP_ENDPOINT` is set anyway — a set variable that does nothing is a
misconfiguration to surface, not to swallow. The clippy CI job compiles the
crate `--no-default-features` so the gate cannot silently rot.

oxsum's own tables are migrated by `oxsum --migrate-only`, a deliberate one-shot step: `Db::migrate`
creates the `oxsum` schema and applies the files under `crates/core/migrations/` that have not run
yet, each in one transaction together with its row in `oxsum._migrations`, under a database-wide
advisory lock so two migrating processes cannot race. A failed migration refuses the step. Serving
never migrates: the server checks the schema is current at boot and refuses to start otherwise —
the compose `oxsum-migrate` service and the upgrade runbook's deliberate migrate are the two
sanctioned ways to bring it current. The same migration step runs Cala's pinned official
migrations and initializes the shared accounting chart, templates and controls. Serving
starts the process-owned accounting runtime with engine migrations disabled. First wallet
use provisions customer account bindings and evidence state as rows in shared tables;
it creates no customer schema, table or index. A legacy `ledger_*` layout is refused and
requires a separate fresh Cala database, not an in-place conversion. See
[Cala operations](cala-integration/operations.md) for runtime-role and restore boundaries.

## Commands

| Purpose | Command |
| --- | --- |
| Start the database | `docker compose up -d` |
| Start the server | `cargo run -p oxsum-server` |
| Migrate only | `cargo run -p oxsum-server -- --migrate-only` (applies pending migrations, prints the schema level, exits — the deploy `oxsum-migrate` step) |
| Validate the environment | `cargo run -p oxsum-server -- --check-config` (runs the startup config parse and prints a JSON verdict without touching the database — issue #619) |
| Collect sanitized deployment diagnostics | `python3 scripts/operator-diagnostics.py --url http://127.0.0.1:3000 --token-file /private/operator-token --env-file deploy/.env --output /private/diagnostics.json` — private inputs, new output; optional token/env flags; fixed counts/presence only ([guide](operator-diagnostics.md), #819) |
| Seed the demo world | `OXSUM_DEMO_SEED=true cargo run -p oxsum-server -- seed` (populates, prints the credentials, exits — see "Demo data") |
| Focused tests (default) | `cargo nextest run -p oxsum-<crate> --test <suite>` or the changed crate's suites |
| Full workspace | `cargo nextest run --workspace` — only true cross-crate changes/shared traits/configuration/migration ordering/workspace dependencies, or a risky candidate freeze; see validation scope below |
| Run the end-to-end demo | `python3 demo/demo.py` (Python dependencies in `demo/requirements.txt`, Node 22+, WASM toolchain and PostgreSQL CREATEDB role; isolated database, stub SDK call, clean offline consumer; see README) |
| Generative sequences, quick run | `PROPTEST_CASES=50 cargo test -p oxsum-core --test generative` |
| Bounded provider exercise | `python3 scripts/bounded-provider-smoke.py --help` (explicit artifacts, shared allowance and isolated runtime; see docs/provider-smoke.md) |
| doubleentry's Postgres tests | `cargo test -p doubleentry --features postgres --test postgres` (spins up its own container via testcontainers; `DOUBLEENTRY_DATABASE_URL`/`DATABASE_URL` set → that server instead, no Docker) |
| Format | `scripts/fmt.sh` (pinned nightly; write) |
| Check formatting | `scripts/fmt-check.sh` |
| Lint changed crates | `cargo clippy -p oxsum-<crate> --all-targets -- -D warnings` (repeat `-p` for multiple changed crates) |

### Validation scope and reuse

Default to the changed crate/test binary. Documentation, frontend-only UI and
single-crate fixes do not require workspace nextest. Core plus server/web is a
true cross-crate change: run the full suite once after focused fixes. A risky
candidate freeze retains its full gate. Frontend, contract/codegen, pinned
formatting and changed-crate strict Clippy checks remain required where relevant.

Reuse prior passing checks when code is unchanged. Rebase-only commit ids and
append-only docs/TODO/decisions edits require no test rerun. If a rebase brings
relevant code changes, run only affected focused tests, not another full suite
to certify the new base. Use failures and behavior changes to choose additional
coverage. Required CI still runs its configured fast tier; post-merge and final
candidate full CI are distinct gates.

## Web dashboard

The dashboard is the React app under `web/` (Vite + React 19 + TypeScript +
Tailwind v4 + TanStack Query, issue #234), built once into `web/dist` and
embedded into the binary — `crates/server/src/spa.rs` serves it at `/app`, with
client-side routes falling back to `index.html`. It replaced the server-rendered
Topcoat dashboard, which retired in issue #256: `crates/web` is now only the
deliberately server-rendered `/verify` and `/bill/{token}` pages plus their
stylesheet and the bills-export row types the server's download routes reuse, and
the server answers every legacy `/dashboard/*`, auth and `/admin` path with a
`301` to its `/app` twin (`crates/server/src/web.rs`).

- `cargo run -p oxsum-server` serves everything; `cargo build -p oxsum-server`
  embeds whatever `web/dist` holds. To rebuild the frontend, `npm ci`,
  `npm run codegen` (after an `openapi.yaml` change) and `npm run build` in
  `web/` — see `web/README.md`; `npm run dev` proxies `/api` to a server on
  `:3000` for iteration.
- In-flight gateway turns are pushed to the dashboard over `/ws/billing` (WebSocket,
  session-cookie auth): a snapshot of the open holds on connect, then started, progress
  and settled events as turns happen. The events come from a process-wide broadcast the
  gateway publishes to — best-effort and in-memory; the watch table stays the record.
- The public `/verify` page needs no login: it posts a proof bundle and a content hash,
  and the server runs `oxsum_verify::verify_bundle` plus the charge and price-binding
  checks, then renders the verdict. When the deployment shipped the wasm bundle, the
  page's `verify.js` loader runs the *same* `oxsum_verify` functions in the browser
  instead (issue #284) — the page is the no-JavaScript floor, the wasm is the
  don't-trust-the-server path. The pure verification logic lives in `crates/verify`
  (`oxsum-verify`); its `wasm` feature exports the `verify_*` functions over
  wasm-bindgen, and `scripts/build-verify-wasm.sh` emits the module into
  `crates/web/verify-wasm/` over the committed placeholders — a cargo build without
  the toolchain still works and the page keeps its server-side form.
- The public bill page (`/bill/{token}`, issue #302) is the customer's side of a
  usage report: the token is the whole credential, `Db::resolve_report_link` turns
  it into the frozen report, and the page renders the figures beside the operator
  key and the ledger head. It is server-rendered and needs no JavaScript; the
  response layer in `crates/server/src/web.rs` sets `Referrer-Policy: no-referrer`,
  `X-Robots-Tag: noindex` and, for the bill only, `Cache-Control: private, no-store`.
  No third-party script runs on it. Pressing **Verify this bill** runs the same
  verifier in the browser over the bundle the page embeds (`bill.js`, issue #305):
  the script fetches the wasm artifact, hashes it, calls `verifyUsageReport` with
  the bundle's own key, and reports what it checked. Without JavaScript the bill
  still renders and the button simply does nothing.

## Docker image

The release image is built by the `Dockerfile` at the repo root. It is a multi-stage build:
the React dashboard is built by the `frontend` stage (Node 22, `npm ci` then `npm run build`),
the `/verify` verifier is compiled to wasm in the `wasm` stage (`scripts/build-verify-wasm.sh`
with a wasm-bindgen CLI pinned to the crate's version), the `builder` stage compiles the
`oxsum` binary in release mode and copies both artifacts over the committed placeholders, and
the runtime stage is `debian:bookworm-slim` plus `ca-certificates`.

```bash
docker build -t oxsum .
docker run --rm -p 3000:3000 -e DATABASE_URL=postgresql://user:pass@dbhost/oxsum oxsum
```

- Build-time only: Node for the dashboard bundle, and the `wasm32-unknown-unknown` target plus
  the pinned wasm-bindgen CLI for the verifier. Neither reaches the runtime image.
- Runtime: `debian:bookworm-slim` plus `ca-certificates`. reqwest uses rustls, so no
  OpenSSL is required. It carries the `oxsum` binary.
- The image never bakes in `.env` (`.dockerignore` excludes it); `DATABASE_URL` points
  at an external PostgreSQL and is supplied at `docker run`, along with the `OXSUM_*`
  settings above. `OXSUM_ADDR` defaults to `0.0.0.0:3000` inside the image so the port
  mapping works. Serving refuses a schema that is not current: run the image once with
  `--migrate-only` first, exactly like the compose `oxsum-migrate` service.

The `Release image` workflow builds this image on every push to `main` (docs-only and
markdown-only pushes are skipped) and smoke-tests it over HTTP against a real PostgreSQL —
that is the only gate that runs the artifact. Pull requests are covered by CI's compile and
test jobs; the image itself is not built on every PR.

## Publishing `verify-oxsum-bill` to npm

The package is built and packed once by the candidate's clean consumer check.
The release path consumes that original verified `.tgz`; it never invokes
`npm publish` in `web/verify-sdk` or repeats prepare/prepack. Build or version
changes require a new candidate run. A locally consistent tarball alone does not
authenticate successful candidate/full-CI provenance.

After explicit publication authorization, select the candidate run/attempt,
source SHA, embedded package version and an unoccupied distribution tag:

```bash
python3 scripts/publish-candidate-sdk.py /path/to/candidate-bundle \
  --sha <40-character-source-sha> --run <successful-candidate-run> --attempt <attempt> \
  --version <embedded-sdk-version> --tag candidate-<version-with-dashes> \
  --registry https://registry.npmjs.org/ --receipt /new/sdk-publication-receipt.json
```

Requirements: Python 3.10+, Node 24/npm 11, authenticated `gh` for candidate
artifact reads, and `OXSUM_NPM_TOKEN` supplied from a secret store with publication
authority for `verify-oxsum-bill`. The helper never sources `.env`. The manual
`release-sdk.yml` workflow provides the same selectors and repository secret;
it does not run on pushes and has no image/deployment action.

The helper snapshots and validates the version-2 candidate online, verifies the
selected SDK version and original SRI, then runs real `npm publish <absolute-tgz>
--ignore-scripts`. Isolated cwd/config/cache/environment prevent ambient npmrc,
proxy or Node preload overrides; package `publishConfig` is refused. npm sees a
bounded ephemeral loopback relay and token. The remote token remains in Python,
which only sends it to the exact selected registry origin and refuses redirects.
The relay checks the original attachment bytes/SRI and only replaces transport
metadata's tarball URL; the gzip archive is unchanged. No lifecycle hook, build,
repack or automatic npm provenance generation occurs.

Before writing, the selected distribution tag must be absent or already point
to the same version. A version already present succeeds only if metadata SRI and
downloaded bytes match exactly and the tag already matches. Different version
bytes, an occupied tag, absent tag on an existing version, auth/network/proxy
errors and redirected/foreign tarball URLs fail closed. The helper does not
move `latest` or any existing tag to a new version. Tag changes require their
own explicitly reviewed registry operation. Publication jobs serialize; external
writers must observe the same exclusion because npm tags have no compare-and-swap.
A partial publish without a receipt is incomplete; retry the same candidate/tag
with a new receipt path to verify it. A missing tag requires explicit repair.

The independent receipt binds source/workflow, candidate manifest hash, original
tarball SHA256 and SHA512 SRI, package/version, registry/tag and final verification.
Keep it before the workflow artifact expires. This tooling is not a claim that
the package was publicly published; no public npm request was made in its local
rehearsal. The historical 2026-11-04 npm E404 observation remains historical.

```bash
python3 scripts/test-candidate-sdk.py
python3 scripts/test-candidate-sdk.py --local-registry /new/sdk-rehearsal-output
```

The real npm rehearsal creates task-owned loopback HTTP endpoints, captures the
actual publish request, verifies uploaded/downloaded compressed bytes, proves
lifecycle hooks did not run, and refuses repeat/version/tag/redirect conflicts.
Only explicit `--local-fixture` with numeric `http://127.0.0.1:<port>/` can bypass
online provenance; it marks receipts `local-fixture` and cannot publish remotely.
Its synthetic package contents do not establish final SDK candidate acceptance.

## Deployment runbook

The deployment is one binary plus one PostgreSQL database; every operational
procedure below is a property of those two pieces. For the managed
self-hosted shape — Compose profiles, initialization, secrets linting,
operator configuration — `docs/self-hosted-install.md` is the runbook and
`docs/self-hosted-upgrade.md` the upgrade/rollback/restore half (issue
#619); what follows here is the same procedures in their development form.

### Backup and fresh restore

Use the [explicit backup/restore procedure](operator-backup-restore.md), which
requires a selected container/database or PostgreSQL URL, publishes a private
snapshot-bound dump/manifest pair and restores only into a new database. Both
shell wrappers remain available; they never source `.env` or discover containers.

```bash
env -u DATABASE_URL CONTAINER=oxsum-core-postgres-1 POSTGRES_DB=oxsum \
  scripts/backup.sh /private/backups
```

`backup-restore-drill.sh` now requires explicit `SOURCE`, `TARGET`, `OUT_DIR` and
connection selection. It never drops the target. Its count comparison verifies
transport/inventory, not whether a server can serve traffic or old proofs.
`rehearse-backup-restore.py --output /new/private/path` tests both connection
modes and snapshot isolation in two disposable containers, retaining private
measured evidence. Old October 22 same-cluster drill measurements do not certify
the current artifact or a representative capacity dataset.

A Cala snapshot includes `oxsum`, the official shared engine, event, balance, velocity, job and outbox tables in `public`; never back up only `oxsum`. The backup helper also inventories retained legacy layouts explicitly.
The helper's repeatable-read snapshot also binds its inventory counts. Retain
sealing/signing keys and runtime image identity separately from the database.
WAL/PITR remains separate operator tooling. Measure your dataset's duration and
disk needs, and check `max_locks_per_transaction`, shared memory and available
storage: the historical ~46,000-table fixture exhausted stock settings. The
Compose PostgreSQL configuration remains the documented starting point, not a
capacity promise. The helper reports settings; it never changes the cluster.

Restore preserves the backed-up schema first; migration is an explicit subsequent
step using the selected artifact. Confirm exact schema/runtime, retained keys,
old bill evidence and new calls before shifting traffic. In-flight reservations
and operation recovery require their own drill; a successful dump/restore count
check does not exercise those workers.

The [development artifact recovery rehearsal](artifact-recovery-rehearsal.md)
uses separate management/Agentgateway processes and current Cala evidence; it
refuses legacy financial conversion. The helper
accepts frozen old/current/compatible binaries and verifier tarball identities,
then exercises two customers, real SIGTERM drain, upgrade, separate restore,
retained keys, offline old/new proofs and new calls. It is a development tier,
not final-candidate evidence.

### Migration ordering

The selected binary runs `--migrate-only` with the migration role before any
serving process starts. `Db::migrate` applies the pinned official Cala chain and
oxsum migrations under a database advisory lock held on a dedicated connection.
Serving uses runtime credentials and only checks exact layout, engine, unit and
template compatibility; customer provisioning creates shared rows, never DDL.
A legacy monetary layout is refused. This adoption initializes a fresh isolated
candidate database and does not migrate historical customer ledgers.

For later compatible upgrades, drain every writer before the selected migrator
runs and test on a new restored copy first. The migration lock coordinates
migrators, not active serving traffic. A failed migration prevents serving; it
never authorizes an automatic reset or fallback to another accounting engine.

### Upgrade and rollback

Upgrade is an explicit migration followed by runtime startup from the selected
artifact. This Cala generation changes the proof wire format: consumers must
use the versioned EvidenceEvent contract. An older decoder cannot interpret new
records as legacy ledger entries. Switching to the old database after candidate
writes is a stale-history switch, not financial rollback.

"Stop" is the first of the signals the server drains on: `SIGTERM` (what
`docker stop` and systemd send), `CTRL_C` on an interactive console, or
`CTRL_BREAK` on Windows. The listener closes and in-flight requests finish.
The drain is bounded: a connection a client never lets go of cannot hold the
process open, so nine seconds after the signal the process exits regardless —
just under `docker stop`'s default SIGTERM grace — and the sweeper settles
whatever the exit left in flight.

Rollback depends on schema and behavior compatibility. `/readyz` requires exact
schema equality, so an older binary cannot be assumed ready against an additive
newer schema. Retain the prior digest, environment and a verified pre-upgrade
backup. A schema-changing rollback restores into a fresh database; no down
migration exists. A same-schema retained artifact may be restarted only after
an operator compatibility decision and the deployment helper's identity checks.

Image promotion consumes the validated candidate archive and creates one
explicit version tag plus an immutable digest receipt. Deploy is a separate
manual workflow with no build/publication call: it verifies candidate provenance,
observed runtime version and published digest, then runs migration and serving
from that exact artifact. The managed helper retains current/previous receipts,
refuses unmanaged containers and drift, and never guesses an automatic rollback
after a failed migration. Follow `docs/self-hosted-upgrade.md` for maintenance,
legacy adoption, failure recovery and same-schema versus restored rollback.

Pull requests run the fast required tier. Release acceptance separately requires
the full CI and image smoke gates on the exact candidate SHA, plus the documented
capacity and external-provider certification. Local screening is not promotion.

### Key rotation

| Secret | Rotates by | What it costs |
| --- | --- | --- |
| `OXSUM_ADMIN_TOKEN` | Restart with the new value | The running admin sessions — the token is the credential, so the old one simply stops working |
| `OXSUM_HEAD_SIGNING_KEY` | Restart with the new seed | Old head and price-checkpoint signatures stop verifying under the new key. The verifying key is published at `GET /api/v1/log/key`, so verifiers fetch the new one — but a head a client archived under the old key is that client's trust anchor; publish rotations so archives know to re-anchor |
| `OXSUM_SECRET_KEY` | **Not a restart** | It seals the upstream credentials in `oxsum.channel_credentials` and the webhook signing secrets in `oxsum.webhook_endpoints`; a new value cannot open them. Rotate by re-entering every channel's upstream keys and recreating the webhook endpoints, *then* restart with the new value — or lose the ability to read what was sealed |
| Database credentials | PostgreSQL's own role/password machinery | Update `DATABASE_URL` and restart |
| Organization API keys | `DELETE`/`POST /api/v1/org/keys` | Per-organization, self-service, no restart |
| Integration credentials | Owner `POST /api/v1/business/integration-credentials`, then `POST /api/v1/business/integration-credentials/{credentialId}/revoke` | Issue a replacement with explicit scopes/customers/expiry and save its secret once. Finish old holds before revocation where possible; the replacement cannot close them. Trusted recovery handles orphaned holds. Legacy global service credentials are disabled and cannot be reissued. |

Two of these are the expensive ones by design: `OXSUM_SECRET_KEY` is the root of
what the database holds sealed, and the head-signing seed is the root of what
verifiers trust — both are the kind of secret a deployment protects in a vault,
never rotates casually, and never loses without a plan for the re-entry the
table above names.

## Continuous integration

CI and the candidate workflow install mold 2.40.0 and sccache 0.19.0 through
`scripts/install-ci-tools.py` (#822). The helper requires Python 3.11+, curl
with `--retry-all-errors`, and x86_64 Linux. It fetches exact official GitHub
asset IDs over HTTPS, with four finite attempts and a 250-second process cap
per URL. On transport failure only, the corresponding pinned official browser
release URL is tried with the same bound. When both URLs fail on transport,
the helper pauses 20 seconds once and makes one more identical round (issue
#1214): the infra failures on record were release endpoints answering 5xx for
longer than curl's own ~4-second retry window. Integrity, oversized-response, local
I/O and TLS trust failures fail closed. Both routes require the same pinned
size/SHA-256 before extraction. Installation uses a private
staging directory and atomic rename into `RUNNER_TOOL_CACHE`; no privileged
tar pipeline runs. An existing cache must match the verified tree or the job
fails without replacing it. Mold's bin directory enters `GITHUB_PATH`.
Sccache's verified cache uses the Actions tool-cache layout; the existing
Mozilla action is pinned to `v0.19.0` and retains runtime-cache setup and
post-run statistics without a latest-release lookup.

The local `install-ci-tool` composite action (#828) restores and saves each
tool's compressed archive independently, keyed by installer content, tool,
runner OS and architecture. There are no partial restore keys. Every restored
archive is copied into private staging and checked again against the pins;
cache provenance never substitutes for byte verification. Valid restored bytes
permit installation without network access. Corrupt caches fail without
extraction and require removal of the affected Actions cache before retry.
Archives are saved immediately after installation so downstream test failures
do not force another cold download. `.github/actions/**` changes select the
Rust gate tier just like workflow changes.

`python3 scripts/test-ci-tools.py` uses only a temporary loopback HTTPS server
and test certificate to check retry, permanent failure, partial/HTML/corrupt
responses, unsafe archives and cache preservation. `fmt` runs this suite.
[Source and hash evidence](roadmap/operator-launch/evidence/verified-ci-tools.md)
records the official assets. Existing required checks and full candidate gates
remain unchanged. New candidate runs require a source revision containing this
installer, like the workflow's other source-owned gate helpers; an older
historical SHA does not silently borrow a helper from a newer revision.


`.github/workflows/ci.yml` runs on every push to `main`, every pull request that
touches more than documentation (`paths-ignore` skips `docs/**` and `*.md`), and a
nightly `schedule` at 03:17 UTC. Each push to `main` gets its own concurrency group
keyed on the commit (issue #549): GitHub cancels a *pending* run when a newer one
joins its group even with `cancel-in-progress: false`, so a shared main group let a
burst of merges drop a push's gate. The nightly and a manual `workflow_dispatch`
ignore the path filter and force the full tier, so main is re-verified within a day
regardless of what the last push touched — including a docs-only push, which
`paths-ignore` never triggered at all.

The gate has two tiers (issue #552, reworked by issue #1214). Every pull request
runs the fast tier: the compile-time checks, the lib/doc tests and the two stage
builds. A pull request also runs the **heavy tier** (`build-tests`, the three
shards, `test-extras`, `solana-e2e`) *before merge* when its diff touches
`crates/**` (core, server, integrations, core's migrations…), `Cargo.toml`,
`Cargo.lock`, `.cargo/**`, `rust-toolchain.toml`, `.config/nextest.toml`,
`.github/workflows/ci.yml`, `.github/actions/**` or one of the helpers the
heavy jobs execute (`filter`'s `heavy` output), or when it carries the
`ci:heavy` label — adding the label re-runs CI on the same SHA. Web-only and
docs-only pull requests stay on the fast tier. Issue #552 had moved the heavy
tier post-merge only; main then went red on 40% of pushes (0% before), nearly
all integration, migration and concurrency breaks a pre-merge run would have
stopped, so the money-path suites now gate the merge again.

The heavy tier also still runs on every Rust-surface push to `main`, the nightly
and a manual dispatch. That post-merge run stays as the safety net for merge
skew — two pull requests that are each green but conflict together — and the
release-candidate gate (`scripts/check-candidate-ci.py`) requires a full green
run on the candidate's own `main` SHA.

The five required checks (`fmt`, `clippy`, `test`, `wasm`, `frontend`) are
unchanged and all in the fast tier, so a light pull request never waits on an
"expected" check. `heavy-tier` rolls the heavy jobs up: it always runs, passes
when the tier does not apply (every heavy job `skipped`), passes when every
heavy job succeeded, and fails when one failed, was cancelled or was skipped
although the tier applied. It is the one name to add to the required checks
once the pre-merge tier has proven itself. A manual dispatch still runs the full
tier on any branch's own SHA:

```bash
gh workflow run CI --ref <branch>
gh run watch   # the newest dispatch's run, until it resolves
```

`workflow_dispatch` ignores the `paths-ignore` filter and forces the heavy tier
the same way the nightly does, so the run proves the branch the way a `main`
push would. Build, test and clippy jobs use `dtolnay/rust-toolchain@stable` —
the runner's stable, no version pin — with the components they need. The `fmt`
job is the exception: it installs the exact nightly named in `rustfmt-nightly`,
so the formatter matches the one the local scripts run:

- `fmt`: `scripts/fmt-check.sh`, using the nightly named in `rustfmt-nightly`
  (the same file the local scripts read). The job installs that toolchain with
  its `rustfmt` component; build and clippy jobs stay on stable.
- `clippy`: `cargo clippy --workspace --all-targets` with `-D warnings`. No database
  is needed to compile: the tree uses no `sqlx::query!` macros, so compilation never
  touches a live database.
- `wasm`: builds the image's `wasm` stage (`docker build --target wasm .`) before
  merge, but only when the change can affect it — `Dockerfile`, `.dockerignore`,
  the manifests and lockfile, `scripts/`,
  `crates/verify/` or a workflow file (issue #296). The job always runs and
  succeeds as a no-op otherwise, so it can be a required check; it is the only
  PR-time gate that compiles the verifier for wasm32.
- `frontend`: builds the image's `frontend` stage (`docker build --target frontend .`)
  before merge when `web/`, `crates/server/openapi.yaml`, the `Dockerfile` or a
  workflow file changes (issue #309). Always runs, no-op otherwise: it is the
  PR-time check that `npm ci`, the openapi codegen and the Vite build all succeed.
- `test`: the fast half of the split (issue #237): `cargo test --workspace --lib`
  plus the doctests, with no postgres service and no integration binaries — the
  heavy test targets (testcontainers, sqlx test deps) never compile in this job,
  so a unit break answers in a few minutes instead of waiting on the full suite.
- `build-tests` (heavy tier — pre-merge per `filter`'s `heavy` paths or `ci:heavy`, `main` pushes, the nightly, manual dispatch): `cargo nextest archive --workspace` compiles every test
  binary once into a `.tar.zst` artifact (issue #276). A second archive builds
  doubleentry's postgres suite with the feature on — its
  `#![cfg(feature = "postgres")]` gate means a plain `--workspace` archive would
  ship an empty binary. `Free disk space` lives here, the only job that still
  compiles the heavy targets.
- `test-shard` (matrix of four, heavy tier): downloads the archive and runs
  `cargo nextest run --archive-file … --partition count:i/4`, so the suite's
  wall-clock is a quarter of one runner's. Each shard gets its own
  `postgres:17-alpine` service and runs the scratch-database sweep before the
  tests — an interrupted run's residue cannot bleed into the next shard's
  timing (issue #271).
The database-backed test-shard jobs have a 20-minute execution budget (#1267).
The previous 15-minute limit canceled two progressing, assertion-clean runs
near 844/886 cases. The three partitions, selected tests and required heavy-tier
check are unchanged; a timeout still fails the gate.

- `test-extras` (heavy tier): downloads the same artifact, extracts both archives, and runs
  the core `generative::`, `seed::`, `jobs::` and server `jobs::` modules
  through `scripts/run-shared-suites.py`. Each module runs in one aggregate
  process with four test threads, preserving its process-local coordination.
  Missing/ambiguous executables, empty module inventories and incomplete runs
  fail instead of silently passing. It also runs the ledger-gated doubleentry Postgres conformance
  suite off the second archive (the vendored crate almost never changes, so
  the gate keys on `crates/doubleentry/`, `crates/core/migrations/`,
  `Cargo.lock`, or `ci.yml` itself), and sweeps stale testcontainers beside
  it (issue #277).

  Docker made doubleentry's suite the one that could not run on a plain
  developer machine — `DOUBLEENTRY_DATABASE_URL` lifts that for local runs —
  which is why the conditional lives in CI rather than a local gate.

The gate is built for wall-clock, not only for coverage (issue #550). `filter` and
`fmt` are the only jobs the compile steps wait on — `clippy` runs beside them,
because its ~130s of lints have nothing to give a build that is already compiling
the same tree. Test binaries are archived with symbols stripped: the `nextest`
artifact was 1242 MB and every shard spent over a minute downloading it. The
disk-space step deletes its four trees in parallel rather than one after another,
and `release-image.yml` imports the `wasm` and `frontend` stage caches that
`ci.yml` exports, so the post-merge image build no longer rebuilds both stages
from scratch. The audit workflow installs `cargo-audit` from its prebuilt
release binary instead of compiling it.

The retired `browser` job that used to gate the Leptos/wasm bundle went with the
Topcoat dashboard (issue #256): `browser_contract` is an ordinary integration
test now — no build step, no `wasm32` target — so it runs inside
`test-integration` like every other suite. The `wasm` job added later gates a
different artifact: the verifier crate the `/verify` page serves, built into the
image's `wasm` stage rather than a Leptos site.

The compile jobs cache the cargo registry and `target/` through
`Swatinem/rust-cache`, so a run that touches one crate does not recompile the
dependency tree. Compiled object files themselves are cached across runs through
`mozilla-actions/sccache-action` (`RUSTC_WRAPPER=sccache`, GitHub cache backend —
issue #237), which is what cuts cold-run compile time once a commit reuses any
of the workspace's dependency graph. On the `main` push the four test shards and
test-extras all run in parallel once build-tests hands them the archive; a pull
request never waits for any of them (issue #552).

A second workflow, `.github/workflows/release-image.yml`, gates the release image
itself: it runs on pushes to `main` and on `workflow_dispatch` — not on pull
requests, where a Docker build per push duplicated the compile for no extra signal.
It builds the `Dockerfile` with `docker/build-push-action` (`load: true`, so the image
lands in the runner's own daemon and is never published) and
`cache-from`/`cache-to` of `type=gha`, so a rebuild after a one-line change reuses the
Rust layers instead of paying for another 20-40 minute release compile. The
built image is then run with `--network host` against the same `postgres:17-alpine`
service container: the runner is Linux, and the service publishes its port on the
runner's loopback, so `DATABASE_URL` names `127.0.0.1:5432` to match that choice. The
workflow waits for `pg_isready`, then polls `http://127.0.0.1:3000/healthz` in a
bounded retry loop and asserts that:

- `/healthz` answers 200. The smoke migrates the schema with a one-shot
  `--migrate-only` container first — serving refuses a schema that is not
  current — so a 200 also means migrations and startup both succeed against a
  real database.
- `/app` answers 200 with `id="root"`, and the hashed `/app/assets/*` script its
  shell names answers 200 — proof that the frontend stage's bundle was embedded
  (issue #234).
- `/login` answers `301` to `/app/login`: the Topcoat pages retired to the SPA
  (issue #256).
- `/style/main.css` and `/verify` answer 200; `/verify` is the server-rendered
  page that hosts the browser verifier.

When an assertion fails the step prints `docker logs` and exits non-zero, so a red run
is diagnosable from its own log rather than by re-running it.

## React dashboard (`web/`, issue #234)

The React app under `web/` is the shipped dashboard — it reached parity and the
Topcoat pages retired to it (issue #256). It talks to `/api/v1` only — no
backend changes were needed.

```bash
npm --prefix web ci          # install the toolchain (Node 22+)
npm --prefix web run test:contract # check OpenAPI (parse + security) and the locale catalogues
npm --prefix web run codegen # check the contract, then regenerate src/api/schema.d.ts
npm --prefix web run dev     # vite dev server, proxies /api to localhost:3000
npm --prefix web run build   # emit web/dist
```

The contract check runs before code generation, including the Docker frontend
stage and its CI job. It rejects unknown security schemes, combined cookie and
machine requirements, denied-key contradictions and changes to the audited
commercial/financial credential boundaries. It parses the full OpenAPI YAML;
these checks do not replace HTTP authorization tests.

The server embeds `web/dist` via `rust-embed` and serves it at `/app`
(`crates/server/src/spa.rs`): extension-less routes fall back to
`index.html`, hashed `assets/` get immutable caching, and a missing asset is
a real 404. Debug builds read `dist` from disk, so a `npm run build` is
visible without a cargo rebuild — this is `rust-embed`'s default, so the
workspace keeps its `debug-embed` feature off (enabling it embeds even in
debug builds). Release builds embed the directory at compile time — the
Dockerfile's `frontend` stage produces it,
so the release image is still one binary. `web/dist` is git-ignored except a
committed placeholder `index.html` that keeps the embed folder present on a
fresh checkout and tells a developer to run the two `npm` commands above when
the server serves it unbuilt. Styling follows DESIGN.md: its tokens are mapped onto
Tailwind v4 theme colors in `web/src/index.css`.

### Lazy-page chunk recovery (#1092)

`node --experimental-strip-types --test web/tests/chunk-reload.test.ts` runs
the reload guard and the recovery around it against a fake window. It covers:

- one automatic reload per 60-second window per tab; a failure inside the
  window, or with storage that cannot be read, shows the prompt without
  checking the server;
- no reload when the server does not answer the check before it, including a
  check still unanswered after 5 seconds, or when `sessionStorage` cannot be
  read or written;
- a second failure during a reload, which waits with the first and reloads
  again only when the user has opened another page;
- one recovery shared by every page in the tab, so a second page's failure
  joins the reload the first one started;
- the `ChunkLoadError` that brings up the reload prompt once the guard refuses,
  or once a reload has not replaced the page within 10 seconds.

The frontend CI gate runs it with the other web checks. `web/` has no DOM test
setup, so the route boundary itself is checked in a browser.

Browser acceptance needs a running build:

1. Load the dashboard, swap the served build for one whose chunk names differ,
   then open a page the tab has not loaded yet. The tab reloads once and shows
   that page.
2. Within a minute of that reload, delete another page's chunk from the served
   build and open that page. The page slot shows the reload prompt, the tab
   does not reload again, and opening another page clears the prompt.
3. Stop the server and open a page the tab has not loaded. The prompt shows and
   the tab stays on the dashboard. Start the server again and press Reload: the
   page loads.

## Test strategy

- Unit tests: inside each module's `#[cfg(test)]`, covering pure logic such as tenant id validation and configuration parsing.
- Integration tests:
  - `crates/core/tests/` exercises the wallet's invariants on real PostgreSQL: isolation, concurrent no-overdraw, hold/settle, idempotency, tamper detection, restart recovery, concurrent migrate; `crates/core/tests/core/identity.rs` covers registration, organizations and API keys, including that the plaintext secret is nowhere in the database; `crates/core/tests/core/sessions.rs` covers login, session authentication, logout and the key role scopes, including that the plaintext token is nowhere in the database and that a session dies with its membership.
  - `crates/core/tests/core/generative.rs` generates random sequences of top-ups, holds, settlements, replays and key collisions and checks each step against an in-memory model of the wallet account's two layers: the outcome the model predicted, the available balance, that it never went negative, the log size, and a proof for every entry the case wrote (including that a changed amount stops verifying). 1000 cases by default, `PROPTEST_CASES` to narrow it locally; a failure prints its seed and the shortest failing sequence. Since settlement-hold pairing (issue #10) a settlement names the hold it releases, and the oracle predicts `HoldNotFound` for a settlement naming a key that is not an outstanding hold. The suite loads `.env` before reading `DATABASE_URL` (issue #18): with the variable only in `.env` it runs for real, and with no database anywhere it skips all cases with a warning rather than failing.
  - `crates/server/tests/` covers the HTTP layer: key auth, error format, full request chains, and that one organization's key cannot reach another's ledger; `crates/server/tests/server/sessions.rs` covers the login/logout/session endpoints, the cookie attributes, and the member/owner key rules over HTTP. `crates/server/tests/server/dashboard.rs` covers the billing WebSocket's contract — the snapshot of open holds, the live events, and that an unknown session is refused; `crates/server/tests/server/browser_contract.rs` covers the server-rendered sliver (`/verify`, its stylesheet) and the `301` map that sends the retired page paths to `/app` (issue #256).
- doubleentry's own tests: changing `crates/doubleentry` requires all of them passing, including its conformance suite.
- E2E: the full top-up → call → verify flow is covered. `crates/server/tests/server/chat_flow.rs` drives login, a top-up, one streaming chat turn through a scripted upstream, the billing events, and then fetches the settlement's proof bundle and verifies it with `oxsum_verify::verify_bundle`; `demo/demo.py` uses deployment owner consent, customer invitation and a labeled synthetic manual receipt, then runs the official OpenAI SDK against a local stub and verifies the immediate settled entry with the packed SDK after its server/database are gone. It fails closed on scratch provisioning, exact charge/reservation or verifier failures; no root `.env`, ordinary database fallback or table reset is used. TODO.md carries the current status.
- Bounded real-provider acceptance: `scripts/bounded-provider-smoke.py` uses an explicit frozen native binary and verifier tarball, a new disposable local database, owner consent, an invited customer, an explicitly synthetic manual receipt and immutable sale terms. It never builds, resets the ordinary database, imports its environment, or sends a payment. See [the provider smoke runbook](provider-smoke.md) for exact inputs and the separate fixture/live paths.
- The exercise permits only the fixed `deepseek-flash` prompt, whole response and SSE, with thinking disabled and 32 output tokens. A separate loopback guard holds the external credential, validates a public destination, preserves TLS hostname verification, and durably reserves the conservative provider cost before each external attempt. The gateway receives only a synthetic local token. The existing run-wide journal bounds five attempts and CNY 0.10; each scenario is claimed once and may send at most once. A crash, timeout or ambiguous response never restores an attempt or permits automatic replay.
- The legacy ignored `real_upstream.rs` / `real_upstream_anthropic.rs` tests are not a spending guard or current launch certification. Do not enable them with live credentials for N14. The [historical T31 call](roadmap/self-hosted-v1/evidence/T31-followup.md) proves only its recorded nonstreaming response. The controlled relay's development evidence does not certify direct production DNS transport or a final candidate.

- Pool-saturation load check (issue #235): `a_saturated_pool_refuses_backpressure_never_a_500` in `crates/server/tests/server/gateway.rs` fires fifty concurrent turns through a three-connection pool against a 250 ms scripted upstream — saturation must answer 429 `POOL_BUSY` with `Retry-After`, never a 500. `#[ignore]`d like the real-provider suite; run it when the pool or the gateway's database access moves:

  ```bash
  cargo test -p oxsum-server --test gateway -- --ignored --nocapture
  ```

## Regression checklist

Before committing, confirm:

- [ ] Branch name matches the branch naming policy above, and the PR links its issue in the title or body where applicable
- [ ] `scripts/fmt-check.sh` and changed-crate `cargo clippy -p oxsum-<crate> --all-targets -- -D warnings` pass, reusing unchanged results
- [ ] With `DATABASE_URL` available, relevant focused suites pass. True cross-crate changes or a risky candidate freeze use one workspace run; unchanged rebases reuse results, and relevant changes need only affected focused checks. Doctests and final candidate full CI remain separate gates.
- [ ] Interface changed: `openapi.yaml`, implementation, tests and callers are all in sync
- [ ] `crates/doubleentry` changed: carries an `oxsum change` comment and an entry in docs/decisions.md
- [ ] UI changed: loading, empty and error states all checked
- [ ] Related docs updated (see the doc update rules in AGENTS.md)

## Release

The release is a single binary plus a Docker image (TODO.md B-10, closed 2026-10-03):
the `Dockerfile` builds the `web/` frontend, compiles `oxsum-server` (which
embeds `web/dist`), and packages the one binary into the image described above. CI
(`.github/workflows/ci.yml`) is the green gate on a fresh clone, and every pull request
also builds the image and runs it against PostgreSQL
(`.github/workflows/release-image.yml`, issue #49), so the artifact a release ships is
checked long before the release is cut.

The release-candidate gate (issue #620, T29) sits between "main is green" and
"a version is published": `gh workflow run release-candidate.yml -f sha=<sha>`
re-runs the fast gate, the wasm/frontend builds, the packed-SDK consumer check
and a no-push image build on one exact promoted SHA, and produces
`candidate-bundle` — the manifest, `SHA256SUMS` and a release-notes draft.
`scripts/release-candidate-smoke.sh` then runs the candidate image on a
throwaway compose stack. `docs/self-hosted-release.md` is the runbook: gate
order, artifact inventory, and the promotion path into `release.yml`'s manual
dispatch.

## Business ownership upgrade preflight (#593)

Before starting an upgraded server, back up the database and encryption/signing keys using the deployment runbook. Run the candidate binary with `oxsum ownership-preview` against the intended database to inspect customer, channel, plan and ledger-schema counts. This subcommand executes before `Db::migrate` and provider preparation; it changes no schema or ownership and makes no provider call. It handles a fresh database (zero counts) and can inspect the legacy schema. Migration 0072 belongs to the historical Business-ownership conversion; the current server never migrates on startup. Cala initialization uses `--migrate-only` on a fresh database and refuses a legacy `ledger_*` layout.

Inspect `GET /api/v1/admin/business` with deployment authority after startup. `initializedAt: null` and an empty business_staff table are intentional: existing customers are never silently promoted. The authenticated setup flow is delivered in T03. New organizations receive business ownership automatically; first wallet use provisions their shared accounting rows without DDL. A schema downgrade is unsupported: restoring the matching database/key backup is the rollback route. Do not dispatch the live Deploy workflow to rehearse migration; use an isolated database and candidate binary.

## Initial business owner setup (#629)

After inspecting the ownership preview/receipt, use the deployment token to POST `/api/v1/admin/business/setup-tokens` with a unique `idempotencyKey` and the intended `ownerEmail`. Deliver its returned secret directly to that person; do not log it or append it to a URL. It expires after 30 minutes. An existing account logs in and POSTs `/api/v1/business/setup` with `{token, businessName}` using the session cookie. A fresh install uses `/api/v1/business/setup/register` with the same fields plus the invited email and a password of at least 12 characters, then logs in through the normal route. Store the returned initial customer API key securely; it is not business authority.

Check `/api/v1/admin/business`: initialization should be non-null and the migration receipt remains unchanged. A process restart never reopens setup. If the mint response was lost, its retry reveals metadata only; mint a new key. If acceptance timed out, inspect initialized status before retrying. Invalid/expired tokens change nothing; initialized businesses require the separate ownership-transfer/recovery workflow, not another public setup. This API stage does not add a setup UI or complete staff role/policy enforcement (T03.b/T24). Use an isolated database for rehearsal; Deploy is not a test command.

### Business authority validation (#630)

Use `cargo nextest run -p oxsum-core -p oxsum-server -E 'binary(business_staff) or binary(business_setup) or binary(oidc) or binary(oauth) or binary(totp)'` for setup, context, policy and second-factor boundaries. These suites create isolated PostgreSQL databases and use real setup/session APIs. Legacy HTTP suites call the scratch-only `oxsum_testkit::set_registration_fixture` when their purpose assumes open registration; it refuses databases outside the test prefix and is never linked into production policy handling. New installs must complete owner setup and set registration policy before following public signup examples.

### Customer lifecycle validation (#633)

Focused checks: `cargo nextest run -p oxsum-core --test customer_lifecycle --test customer_upgrade --test dunning --test suspension` and `cargo nextest run -p oxsum-server --test customer_lifecycle --test suspension`. Customer tests exercise real setup and session authority, archive/admission races, independent reasons, audit rollback and historical proof preservation in isolated PostgreSQL. The HTTP suite sends actual gateway calls to a loopback provider before/after restoration; no paid call is required.

### Customer invitation upgrade and checks (#634)

Migration 0076 extends existing links without changing their IDs, hashes or expiry. It adds nullable pending-customer terms and business ownership, then keeps the original organization/profile identity trigger compatible with signup/team/demo paths. Existing links remain single-use; the current API requires idempotency keys for new links and direct member POSTs return 403. No new environment setting is required. Run core `invitation_consent` and `invitation_upgrade`, server `invitation_consent` and the existing invitations/members/email/antibot suites against testkit scratch databases. The new creation/revoke endpoints send no mail unless the team request explicitly supplies `email`; tests use a local SMTP stub.

### Scoped integration smoke client (#638)

`python3 examples/scoped-integration/client.py --help` documents the standard-library
client. `OXSUM_INTEGRATION_SECRET` is an example-only environment variable containing
an owner-issued oxs-int- secret; it is not read by the server. The client reads only
a selected customer unless the explicit `meter --confirm-metering` command is used.
Run it against isolated test funds first. The production-router test
`cargo nextest run -p oxsum-server --test integration_credentials` launches this
client against loopback PostgreSQL-backed fixtures and checks replay/isolation.
See the [example runbook](../examples/scoped-integration/README.md) for issuance,
required event prices and exact negative cases. No paid provider is called.

### Developer examples and the fresh-install gate (#617)

`docs/integrations.md` is the supported-surface matrix — every claim cites the
suite that proves it; `docs/unsupported.md` is the refusal catalog. Runnable
walkthroughs live beside the existing examples:

- `examples/consumption/` — the full customer journey (invite → redeem →
  manual-receipt top-up → metered gateway call → usage/bill → evidence bundle
  → offline verify with `verify-oxsum-bill`).
- `examples/scoped-management/` — mint a scoped integration credential, read
  its customer, bill an event, read the operation back.
- `examples/webhook-tools/` — `sign-and-replay`, `dedup-check` and
  `retry-storm` against the versioned merchant intake.
- `examples/solana-topup/` — the Solana rail on a real chain
  (issue #1117): intent → reference-marked transfer → confirm and the
  unattended `solana-deposits` poll path. Needs a Solana RPC endpoint — a
  local `solana-test-validator` is the reproducible choice (the devnet
  faucet answers HTTP 410) — and is deliberately **not** in
  `scripts/verify-examples.sh`, whose gate stays chain-free.

`scripts/verify-examples.sh` builds the server and SDK, provisions a random scratch
PostgreSQL database through the explicitly selected admin connection, and runs
all examples on a loopback listener with generated owner credentials. It never
loads the checkout's `.env`, seeds a default password, falls back to an ordinary
database, or changes example dependencies in the source checkout.

```bash
python3 -m venv .venv-examples
.venv-examples/bin/pip install -r scripts/verify-examples-requirements.txt
PYTHON=.venv-examples/bin/python scripts/verify-examples.sh
```

Prerequisites: PostgreSQL 17 with CREATEDB authority, Node 22+, Rust, the wasm32
target and the lockfile-matched `wasm-bindgen` CLI. The default provisioning URL
is the local Compose postgres database. `--database-url` (or exported
`DATABASE_URL`) selects one explicit endpoint; only `sslmode` is accepted as a
URL query option. Creation and removal use the same connection. The supplied
database is never used by the application. A failed create starts no listener;
a failed cleanup is a failed run with the owned database name retained.

Both the demo and this runner require Python 3.11+ for the pinned gateway helper,
explicitly migrate their fresh database and start
checksum-pinned Agentgateway on private loopback listeners. The first run may
download the pinned binary from GitHub; later runs verify and reuse it. Read-only
model discovery on the private gateway confirms the new route is loaded before
any billable call. Management and inference use separate base URLs.

Use `--binary /path/to/oxsum --sdk-tarball /path/to/package.tgz` to exercise exact
existing artifact bytes without rebuilding. The runner copies both before use
and records their SHA-256 digests. `--examples-root /path/to/checkout` selects
maintained example sources (including the shared consent bootstrap); the
default is this checkout. `--output /new/private/directory` retains a sanitized
`result.json`, source-file hashes, the SDK tarball and private logs. Logs may
contain disposable credentials and remain mode 0600 in a mode 0700 directory;
console output contains assertion counts only.

Any failed or skipped essential assertion fails the runner. The only allowed
skip is the fixture's explicitly absent witness signature, separately counted.
The server and scratch database are stopped/removed before the independent
consumer verifies its retained fixture. The fresh customer's closed-day bundle
is empty; verifying the immediate new settlement belongs to `demo/demo.py`.
All funding and callback traffic here are local fixtures, not payment-provider
certification. The release-candidate gate uses the same runner.

Isolation failure-path checks:
`python3 -m unittest discover -s scripts -p test_verify_examples.py`.

### Business provider authority tests (#641)

`cargo nextest run -p oxsum-core --test business_providers --test provider_upgrade --test channels -p oxsum-server --test business_providers --test admin` exercises real setup/session authority, atomic audit faults, replay/rotation, pool concurrency across business and recovery paths, foreign configuration and pre-0078 provider preservation. Use isolated PostgreSQL 17 testkit databases. No provider call is made on configuration save. The focused command does not replace cross-crate workspace/shared-process gates or T06.b destination-policy tests.

### Provider destination policy (#642)

New/legacy channels default to public HTTPS. Approve an internal service through the owner connection API (or authenticated deployment recovery) with `destinationPolicy: {"network":"internal","allowedIps":["10.0.0.10"]}`. The allowlist is exact, at most 16 addresses, and changes require owner authority. DNS answering an unapproved address refuses the request. Use network DNS/firewall configuration that matches these explicit addresses; environment HTTP proxy variables do not affect provider requests. Redirects are never followed. A TLS certificate must still match the configured hostname. Link-local metadata and special infrastructure addresses remain forbidden even with an internal approval.

The bootstrap environment accepts `OXSUM_UPSTREAM_DESTINATION_POLICY` as the same JSON object; default is public. It is used only when seeding an empty channel directory, never to overwrite a running deployment's settings. Existing HTTP/internal channels must be reviewed and reauthorized before traffic resumes; migration preserves their secrets and history but does not infer approval. Use the explicit owner connection check for a non-inference HEAD, then independently test supported model behavior with separate billable-call authorization.

Migration 0079 snapshots upgrade-time coordinates for old task rows. Stop admission and drain old tasks before upgrading whenever possible: earlier versions did not retain the submitting endpoint/credential, so the upgrade cannot recover a route already changed before it ran. New tasks retain their original sealed credential and destination policy until terminal. Preserve the sealing key for these snapshots in backups/restore; changing a channel key or endpoint does not revoke an already admitted task. Cancel/drain old tasks and revoke the provider credential upstream when required. No new cross-customer ledger or proof identity is introduced.

Focused checks: `cargo nextest run -p oxsum-core --test provider_destination_upgrade --test business_providers -p oxsum-server --test provider_destinations --test tasks --test gateway`. The policy/DNS/redirect matrix is in the core and integrations lib tests. All test providers are loopback stubs with explicit internal approval; no paid call is part of the gate.

### Customer serving permissions (#644)

Run `cargo nextest run -p oxsum-core --test serving_access -p oxsum-server --test serving_catalog --test gateway --test fallbacks --test experiments --test tasks --test groups --test heads --test apis --no-fail-fast` with the isolated local test database. Core checks verify key/customer/channel intersections, permission snapshots, denied credential opening and fail-closed unknown/revoked/expired keys. HTTP regressions check catalog/estimate/checkpoint filtering, original experiment names, fallback aliases and task recovery after permission edits. The [protocol matrix](roadmap/self-hosted-v1/PROTOCOL-MATRIX.md) records current adapter limits; full cross-crate validation remains required.

### Merchant encryption startup check

Business merchant versions use the existing `OXSUM_SECRET_KEY` AES-GCM key. The server refuses startup when any current or historical merchant credential cannot open, or when merchant rows exist without the key. Preserve this key with database backups: rotated historical signing contexts still need it. Merchant settings saves validate structure and destination syntax locally and make no external request. Core and router regression tests are `cargo nextest run -p oxsum-core -p oxsum-server --test merchants`; they use isolated scratch databases and no real merchant credentials or payment calls.

## Isolated streaming capacity measurement

`DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres scripts/soak.sh`
runs the small, explicitly ignored `capacity` suite against a per-run scratch
database. `scripts/soak.sh --d09` selects 1,000 independent customer billing
accounts, 10,000 keys, 100 concurrent five-second stub streams and 20 scheduled
admissions/second for five minutes. No existing customer database or real
provider is used. The script requires a database and fails rather than skipping.

`scripts/soak.sh --endurance` selects the same 1,000-account / 10,000-key /
100-slot population, five-second streams and **10 offered calls/second for eight
hours**. Both profiles are local-fixture workloads. Reference capacity still
requires the declared 4-vCPU / 8-GiB Linux host; D09 retains the 20 completed
calls/second and less-than-100-ms p95 overhead targets. Passing the accounting
assertions does not certify throughput, hardware, real providers or a candidate.

Override `SOAK_CUSTOMERS`, `SOAK_KEYS_PER_CUSTOMER`, `SOAK_CONCURRENCY`,
`SOAK_RATE`, `SOAK_SECONDS` (1–28,800), `SOAK_STREAM_MS`, or `SOAK_POOL` as needed.
`SOAK_BASELINE_SECONDS` (default 10, maximum 300) measures the identical scripted
upstream directly before starting gateway measurement. `SOAK_CHECKPOINT_SECONDS`
(default 60, maximum 3,600) sets periodic observation spacing. Record all
overrides and host/DB resource limits, including container limits, with evidence.
Serialize heavy builds and other load tests while measuring.

`SOAK_REPORT` must name a new `.json` file; its sibling `.jsonl` retains flushed
startup, baseline, periodic checkpoints and the final report. The script creates
a unique directory under ignored `local-notes/capacity/` when no path is given.
Existing evidence is never overwritten. An interrupted run has no successful
final report and cannot pass endurance. Offered, submitted, completed, failed,
scheduler-skipped and capacity-skipped work are distinct. Missed slots are not
backfilled; completion rate includes the final stream drain. Live progress
counters are observational; final counters are read after all requests join.

The normal production jobs worker runs against the isolated fixture database,
including hold recovery, financial reconciliation and local payment queues.
No external webhook, payment, witness, Solana or bill-sync destinations are
configured; upstream price sync is disabled. Each periodic checkpoint uses one
read-only repeatable-read snapshot for Cala wallet balances, usage, operations
and holds. It compares every customer's settled funds to funding minus usage,
and reservations to watch rows, and checks individual operation/usage identities.
Failed jobs, incorrect charges or conservation errors fail the run. Process RSS,
database size/connections/lock waits/deadlocks, pool usage and per-kind job runs
are retained. Final checks additionally require each submitted call to succeed
at seven minor units, its exact per-customer balance, and zero holds/reservations;
a sweeper closing a leaked hold for zero cannot hide a fault.

Percentiles use nearest rank. Total latency minus the scripted upstream delay
is an overhead upper bound, not a pure gateway CPU measurement. See
[the historical D09 result](roadmap/self-hosted-v1/evidence/closeout-capacity.md)
and [the native/combined comparison](../examples/agentgateway/COMPARISON.md).

The `payment-fulfillment` periodic job drains accepted payment events and up to
100 paid orders every five seconds, under a per-kind leader lock. A worker's
five-second polling interval adds scheduling latency; this is separate from
daily reconciliation. Inspect the normal jobs surface for retries or dead runs.


Job due-time fixtures must use PostgreSQL `clock_timestamp()` when exercising
`claim_due_jobs`, whose due predicate uses the database's clock. A host-current
instant can still be in the future on a Docker/remote database. The failure
fixture checks the returned backoff against a database instant before failure,
then deliberately makes its own row due with SQL for the next attempt. It keeps
the production due predicate and five-attempt budget unchanged (#770).
### Local payment recovery fault smoke

After preparing the pinned stack in `infra/hyperswitch/` (#757), pass its tool
directory and the exact binary to the isolated fault runner (#760):

```bash
python3 scripts/hyperswitch-recovery-smoke.py \
  --sandbox /absolute/path/to/infra/hyperswitch \
  --binary /absolute/path/to/oxsum
```

It requires the dummy-only local merchant, starts a loopback fault proxy, and
uses the stack's isolated smoke database/listener. Both successful switch
create responses are dropped; oxsum must recover by GET without reissuing.
An explicit duplicate refund is also refused by the switch and repeated reads
preserve identity/amount. The runner changes only in-memory routing, leaves
the persistent stack configuration intact, and shuts down its proxy/listener
and own database. No real PSP or model is called; provider-delivered callbacks
and browser checkout remain distinct acceptance.

### Legacy deposit refund recovery smoke

After preparing #757's pinned local dummy stack, run:

```bash
python3 scripts/deposit-refund-smoke.py \
  --sandbox /absolute/path/to/infra/hyperswitch \
  --binary /absolute/path/to/oxsum
```

The runner reuses the sandbox's isolated database/listener harness and creates
one legacy deposit. It drops the successful refund POST response, checks exact
retrieval recovery and repeated local reversal, then applies duplicated locally
signed callbacks. It requires the dummy-only fixture marker and stops its own
proxy/listener and drops only its scratch database. The legacy deposit's wallet
units are reported separately from provider minor units; no order conversion is
implied. No real PSP, model, automatic callback or browser claim is made.

### Sale editor verification (#731)

Run `node --experimental-strip-types --test web/tests/sale-draft.test.ts` on
Node 22+ for exact money/rule round trips, bounds, invalid precision and UTC
half-open schedule boundaries. Build with `npm --prefix web run build`.
`cargo nextest run -p oxsum-core --test sale_books --test sale_heads -p oxsum-server --test business_prices`
checks authority, concurrent revisions/windows, pinned snapshots, signed sale
binding and all production-router operations. Browser acceptance additionally
requires creating, publishing and activating a book, two customer assignments,
a retained draft after conflict and a call whose exported charge matches preview.
### Collection configuration and exact money checks

`OXSUM_DISPLAY_CURRENCY` and `OXSUM_DISPLAY_RATE_PER_CREDIT` bootstrap Business
collection terms once when both are configured. After persistence, change
collection through the owner's Business settings; editing env or a customer's
display preference does not reprice payments. No configured collection terms
means new provider/manual fiat orders fail closed. Existing orders retain their
pinned conversion. Legacy credit-denominated admin receipts retain their units.

Check the touched exact decimal/quote helpers with:

```bash
node --experimental-strip-types --test web/tests/money.test.ts
```

The script uses the project's supported Node 22+ runtime and no network or paid
service. Backend collection fixtures explicitly adopt their rate; setting only a
customer display preference no longer configures collection.

### Recover a historical plan-refund allocation

`cargo run -p oxsum-core --example recover_plan_refund -- --refund <uuid>
--session-file <private-file>` previews one confirmed plan refund against the
explicit `DATABASE_URL`; `--apply` commits its source-linked correcting entry
and document allocation. A personal business-context `FundsWrite` session is
required. The command does not load `.env`, migrate the database or call a PSP.
The [recovery runbook](plan-refund-recovery.md) defines amount checks, replay,
review suspense and unsupported legacy combinations.


### Plan statement lifecycle locks (#811)

With the normal explicit local PostgreSQL test URLs, run:

```bash
cargo nextest run -p oxsum-core --test plan_statement_locks --test plan_statements --test plan_refunds --test journals --test plan_refund_conservation
cargo nextest run -p oxsum-server --test plan_statements
```

`plan_statement_locks` uses dedicated scratch databases and actual PostgreSQL
transactions. It observes a blocked backend before checking `NOWAIT` ownership;
no fixed sleep decides which operation holds the lock. The refund/review case
pauses a verified refund at the real ledger append lock. The stale-candidate
case holds the owning plan while committing payment or a future due date, then
checks the next sweep leaves the plan unsuspended. The keyset progress test
uses a one-row page with a locked oldest plan, ensuring the next page is still
processed. These fixtures do not contact a payment provider.

### Correct historical duplicate plan usage

After migration 0111, use `cargo run -p oxsum-core --example correct_plan_usage --
--journal UUID --session-file PATH --reason TEXT --key KEY` with an explicitly
supplied `DATABASE_URL`. The default previews without writes; `--apply` commits
one verified correction or an audited refusal. Owner/finance personal business
authority is required. The [runbook](plan-usage-correction.md) defines supported
sources, payable handling, exit status, exact-source review and inert replay.

### Business model editor checks (#818)

`node --experimental-strip-types --test web/tests/provider-draft.test.ts` covers
complete optional/conditional/supplier-cost round trips, exact amount bounds,
mode changes, fallback order and explicit cache expiry. The frontend CI gate
runs it alongside the existing money and sale editor checks. `npm run codegen`
and `npm run build` in `web/` validate the unchanged business contracts and UI.
The current `business_providers` HTTP fixture remains the runtime authority,
replay and no-forbidden-effects check. Browser desktop/mobile, both locales,
keyboard and retry acceptance must be separately observed; a build is not that
evidence.


### Statement financial review (#820)

Run the PostgreSQL conservation, retained-void, admission and lifecycle cases with:

```bash
cargo nextest run -p oxsum-core -p oxsum-server \
  --test statement_review_finance --test plan_statements \
  --test plan_statement_locks --test journals --test plan_refunds
```

The fixtures preserve historical document-only voids and duplicated usage through
normal immutable guards and official ledger APIs. They compare actual Cash,
Receivables and RefundPayable postings, block real wallet admission, and inject a
statement-write fault after the ledger append to prove transaction rollback.
No provider is called. The [evidence](roadmap/operator-launch/evidence/statement-review-finance.md)
records baseline failures and final checks; complete release acceptance is separate.

### Dispute resolution transaction checks (#826)

With an explicit local test `DATABASE_URL`, run:

```bash
cargo nextest run -p oxsum-core --test dispute_atomicity --test refunds --test plan_refunds --test plan_usage_corrections
cargo nextest run -p oxsum-server --test refunds
```

`dispute_atomicity` observes real PostgreSQL blockers while a chargeback waits
at the ledger append lock, then proves a conflicting or same-lost decision waits
behind its owner. It also checks plan-before-dispute ordering with `NOWAIT`,
injects an audit-insert failure after ledger append, and compares original ledger,
journal, statement, dispute and audit snapshots after rollback. Old middle-phase
entries are created through the existing public ledger seam and refused without
new cash. The corrected-source fixture repeats the rollback check for review
suspense. No payment provider or live customer data is used.

### Checkout route regression checks (#835)

With the explicit local PostgreSQL test URL, run core `merchant_routes`,
`merchants` and `payment_orders`, and server `checkout_routes`, `payments` and
`merchants`. The HTTP fixture uses a loopback Hyperswitch-shaped service, tests
new owner-created merchants without environment bootstrap, and counts provider
calls to distinguish recovery from a new checkout. Migration 0112 requires the
full workspace gate before integration. Browser/PSP certification is separate.

### Non-plan chargeback source checks (#840)

With explicit local PostgreSQL URLs and an empty worktree `.env`, run:

```bash
cargo nextest run -p oxsum-core --test nonplan_chargebacks --test refunds --test dispute_atomicity --test bundles --test payment_orders --test merchant_events
cargo nextest run -p oxsum-server --test refunds
```

`nonplan_chargebacks` covers original unspent/spent/repayment funding, later
top-ups, pending reservations, exact partial amounts, fractional rejection,
prior refunds, excessive cumulative case cash, unsupported legacy effects,
missing fulfillment, source locking and atomic promo rollback. Concurrency tests
observe real blocked PostgreSQL backends. No PSP or paid service is called.
The [source-review runbook](dispute-resolution-review.md) describes review
suspense and the explicit #841 refund/#842 chargeback historical correction boundaries.

Non-plan fulfillment uses a shared `Db` pre-checkout queue of
`max(1, (max_connections - 1) / 3)` slots; reuse/clone the process handle rather
than creating independent wrappers around one pool. It needs three connections
for the guard and existing independent grant operations; a smaller pool returns
`PoolBusy` before a grant. The production recommendation is still a floor of ten.
Contended source locks do not park pool connections: finance and inbox retries
receive `PoolBusy`; fulfillment retries off-pool within five seconds. Separate
processes coordinate through the same PostgreSQL try-lock. These are bounded
retry semantics, not an unlimited-load guarantee.

Successful initial and replayed non-plan fulfillment explicitly awaits release
of the source transaction before returning. SQLx's dropped-transaction rollback
is asynchronous and cannot establish that a caller may immediately request a
refund. Refund worker claim contention returns no lease (`None`), so a later
sweep can retry without consuming a provider attempt.


### Daily plan recognition

Migration 0113 retains old versions as policy 1 and pins new publications to policy 2. The durable hourly `plan-recognition` job catches up at most 200 eligible periods per pass through `Db::run_plan_recognition`; busy plan rows are skipped without starving later candidates. Current database time is authoritative. Exact period/day keys and the surrounding plan/journal/ledger transaction make retries safe; missed days post on the current UTC booking date with their original service dates retained. No new environment variable or recognition HTTP endpoint is required.

Focused daily accounting acceptance: `cargo nextest run -p oxsum-core --lib -E 'test(plan_recognition)'` with the standard PostgreSQL variables. It uses original immutable service bounds established by a private test-only activation clock, verified merchant fixtures and the real ledger. Legacy financial regression suites explicitly seed historical v1 publications instead of changing current publisher behavior.


Evidence minting freezes exact artifact inputs durably in `evidence_mint_inputs`
before appending its deterministic scope marker. An atomic unique scope insert selects
the winning snapshot; concurrent mints reload it and return the persisted descriptor.
No database connection is retained across nested ledger calls.
If a process fails after marker append but before exported bytes persist, retry
uses those frozen inputs even when later refunds or daily recognition have landed.
An older orphan marker with no matching captured inputs explicitly refuses
publication rather than serving an export bound to a different digest. Existing
stored bundles remain unchanged; independent ledger verification still requires
the retained trust inputs and stays within the documented proof scope.


Drain old server/workers before starting a binary that publishes policy 2. A
versioned ledger history does not make concurrent old writers safe: an older
refund worker does not know the daily earned/deferred allocation. Use the normal
single-writer self-hosted upgrade procedure and preserve the original exports.


The Bills retained-trust behavior tests run with
`node --experimental-strip-types --test web/tests/retained-head.test.ts`.
After `scripts/build-verify-wasm.sh`, run the real cryptographic regression suite
with `node --experimental-strip-types --test web/tests/retained-head-wasm.test.ts`.
For an already built verifier, set `OXSUM_VERIFY_WASM_DIR` to its directory; missing
or placeholder WASM fails this suite. The tests reuse engine-generated Merkle
fixtures and generate a separate signing key to exercise actual signatures,
consistency, altered roots/paths, origin changes and empty-head limitations.

### Borrowed ledger connection regressions (#856)

Run `cargo nextest run -p oxsum-core --lib -E 'test(ledger_source::tests)'`
against the test PostgreSQL cluster for the canonical-reader and transaction
connection regressions. They cover a single-slot pool, concurrent transactions
occupying every slot, repeatable-read visibility, uncommitted append/replay,
credit repayment and settlement, canonical metadata/dimension tampering,
malformed source evidence, missing/foreign tenants, storage errors and
transaction-local period/day seals. `wallet`, `plan_refunds`, `nonplan_chargebacks`
and `journals` cover the existing financial behavior. Because these helpers are
shared by wallet, accounting and server paths, use the complete workspace suite
before integration, plus strict workspace Clippy and formatting.

Read through `ledger_source::entries_in` when a caller already owns a database
connection; never call pooled `LedgerStore::get` while retaining a transaction.
`Wallet::verified_source_hash_in` refuses missing
or malformed/hash-mismatched sources without swallowing database errors. A batch
reader reports corrupt entries individually; it does not mark an unsequenced
entry as official evidence. Source ownership, raw-key equality, account meaning
and the snapshot isolation level remain the consumer's responsibility.

Customer evidence portal checks use
`node --experimental-strip-types --test web/tests/evidence.test.ts` and, after
building the verifier, `node --experimental-strip-types --test web/tests/evidence-wasm.test.ts`.
The latter also accepts `OXSUM_VERIFY_WASM_DIR`. It fails on missing/placeholder
artifacts and tests real digest/inclusion/signature behavior, including a genuinely
signed foreign origin that the UI must independently reject. Raw evidence JSON
is passed unchanged to WASM and downloaded without JavaScript integer rounding.

### Exact non-plan refund recovery (#841)

`cargo run -p oxsum-core --example recover_nonplan_refund -- --refund UUID
--receipt UUID --session-file PATH --reason TEXT --key KEY` previews one exact
historical source. The command requires explicit `DATABASE_URL` and current
owner/finance Business authority and never discovers dotenv, migrates, creates a
wallet or calls a provider. Apply additionally requires `--apply
--expected-revision SHA256` from the reviewed preview. Refusal/error exits 2;
proposed/applied output exits 0. See the complete
[workflow and evidence requirements](nonplan-refund-recovery.md).

The `nonplan_refunds` integration suite covers exact source allocation,
historical restitution, pure previews, source revision conflicts, authority,
cash/report dates, late terminal effects, receipt identity, provider/grant
fences, atomic rollback, parent lock ordering and single-connection callbacks
and recovery. Its controlled fulfillment regression pauses SQLx's queued Drop
cleanup and verifies source ownership is already released on success. Run it
with core `refunds`, `plan_refunds`, `plan_refund_conservation`, `payment_orders`
and the server `refunds` suite, then the complete workspace for migration and
shared accounting changes. CLI argument checks use `cargo test -p oxsum-core
--example recover_nonplan_refund`. Tests use isolated PostgreSQL fixtures and
never call a PSP; [development evidence](roadmap/operator-launch/evidence/nonplan-refunds.md)
does not certify a production correction or release candidate.

Application key lifecycle regressions are
`cargo nextest run -p oxsum-core --test application_customer_keys` and
`cargo nextest run -p oxsum-server --test application_customer_keys` with the test
PostgreSQL cluster. The example needs explicit `OXSUM_APPLICATION_CREDENTIAL`,
`OXSUM_APPLICATION_CUSTOMER_ID`, `OXSUM_APPLICATION_MODEL` and a task-owned
`OXSUM_APPLICATION_KEY_STATE` file; see its README. These are example-only inputs,
not server configuration or authorization to use an external paid provider.

### Exact historical non-plan chargeback recovery (#842)

`cargo run -p oxsum-core --example recover_nonplan_chargeback -- --dispute UUID
--receipt UUID --session-file PATH --reason TEXT --key KEY` previews one exact
old DrCash/CrCreditLine loss. Explicit DATABASE_URL, an existing wallet and live
personal Business owner/finance authority are required; the command never loads
dotenv, migrates, scans all disputes or calls a PSP. `--apply --expected-revision
SHA256` pins the inspected source. Refusal/error exits 2. See the
[recovery runbook](nonplan-chargeback-recovery.md).

The `legacy_chargebacks` suite covers clamped/complete Cash, pure previews,
partial cases, spent/held/replacement source, credit repayment origin, prior
returns, exact revision/concurrent apply, current authority, audit rollback,
canonical corruption, official reversals and one-connection recovery. Run it
with `nonplan_chargebacks`, `nonplan_refunds`, `refunds`, `dispute_atomicity` and
server `refunds`; a new migration and source-reader change require the full
workspace gate. CLI parser checks use `cargo test -p oxsum-core --example
recover_nonplan_chargeback`. Validation remains in progress until recorded.

### Release dependency audit scope (#925)

The server ships PostgreSQL support. `python3 scripts/check-release-dependencies.py`
walks the locked active Cargo build graph from `oxsum-server` across all platforms and fails
if `sqlx-sqlite` or `libsqlite3-sys` becomes reachable. The Audit workflow runs this
guard and its fault fixtures before `cargo audit`, including changes to the audit
configuration and guard itself. Do not enable optional workspace-wide features
when measuring the production server graph. `cargo tree -p doubleentry --features
sqlite -i libsqlite3-sys` deliberately shows the separate optional engine backend.

RUSTSEC-2026-0459 remains present in that optional SQLite backend; its exclusion
from the PostgreSQL release audit is conditional on the guard. The backend is not
certified safe or supported by this release. sqlx 0.8.6 constrains its native
dependency to ^0.30.1, while the advisory requires >=0.39.0; revisit when a compatible
patched path exists. The unmaintained optional `astral-tokio-tar` warning remains
visible. No dependency versions change for this scope correction.
### Application notification receiver fixture

`python3 -m unittest discover -s examples/application-notifications -p 'test_*.py'`
checks independent original-byte HMAC, durable SQLite deduplication and
current-state reconciliation. The Rust application_notifications HTTP suite
passes actual signed Rust bodies to Python as stdin, not secret-bearing command
arguments. See [receiver setup](../examples/application-notifications/README.md)
for the explicit loopback destination and example-only environment variables.

### External application acceptance fixture

Run `scripts/check-embedded-application.sh` for the separate Python/SQLite consumer
against separate isolated oxsum management and pinned Agentgateway listeners.
The management router is used directly, without the test forwarding middleware. It builds the verifier WASM/tarball,
installs a clean consumer, runs legacy/Cala scope checks and Python
durability/signature checks, then selects the `embedded_application` module in
the aggregate `server` test binary. That listener test verifies real offline
exports and nine negative trust/scope/tamper cases. This takes the shared heavy Cargo slot; serialize
it with other worktrees. PostgreSQL, Python 3.11+, Node 20.16+, the wasm target and
matching wasm-bindgen are required. No external payment/model call runs.

The `OXSUM_EMBEDDED_VERIFIER` fixture variable points to that prepared consumer
when executing the listener test directly. Without it the ordinary test still
checks original evidence natively but explicitly skips the packed-JavaScript step.
The application runtime uses `OXSUM_APPLICATION_CREDENTIAL` and the optional signed
receiver `OXSUM_NOTIFICATION_SECRET`; neither is an owner login. See the example
README for private-store lifecycle and the limited local checkout page.

## Cala foundation checks (#1271)

The integration branch pins Cala 0.37.0 and SQLx 0.9.1. Retain both SQLx time and
chrono codecs; vendored macro users explicitly prefer chrono in `sqlx.toml`.
The declared MSRV remains Rust 1.98; verify it with `cargo +1.98.0 check -p
oxsum-core --locked` as well as the recorded Rust 1.99.1 build.

Cala foundation PostgreSQL tests use `OXSUM_CALA_TEST_DATABASE_URL` pointing to a
new database named `oxsum_cala_integration_<unique-run>`. They refuse other names
and retain this database. They do not reset existing development or experiment
databases. Run `cargo nextest run -p oxsum-core --lib -E 'test(/^accounting::/)'`.
An unset URL skips the database cases and is not validation evidence. Run the
pure encoding checks with `cargo nextest run -p oxsum-verify --lib -E
 'test(/^accounting::/)'`. All worktrees use the existing shared target directory.

Cala's pinned packages include SQLx offline query metadata. `.cargo/config.toml`
defaults `SQLX_OFFLINE=true` so compiling with a runtime `DATABASE_URL` does not
query or require engine tables in that database. Override it only while
intentionally regenerating dependency query metadata against an isolated schema.
`python3 scripts/cala-evidence-vectors.py` regenerates the independent accounting
protocol golden vectors with Python's standard library.

Run the isolated P1 database contracts with
`python3 scripts/check-cala-foundation.py --env-file /absolute/path/to/.env --evidence-dir /absolute/path/to/evidence`.
The helper creates one uniquely named candidate database in the local Compose
container, runs the accounting tests, and retains its database, manifest and log.
It never reuses or drops an existing database. Set `DATABASE_URL` directly to
omit `--env-file`; `--postgres-container` selects a different local container.

For the P2 adapter contracts use the same runner with `--adapter`. It creates
a fresh retained P2 database and sets `OXSUM_CALA_ADAPTER_TEST_DATABASE_URL` for
the filtered tests. Missing test URLs are reported as not executed; an ordinary
lib test run without this environment is not database acceptance evidence.

## Cala migration and process lifecycle

The direct graph pins Cala 0.37.0 and SQLx 0.9.1. Credits use the custom
`OXSUM_CREDIT_MINOR` unit: one engine unit equals one integer minor unit.
Read [the integration operations guide](cala-integration/operations.md) before
starting a fresh candidate. Serving performs compatibility checks and starts
one Accounting/Jobs runtime; only `oxsum --migrate-only` executes DDL.

`OXSUM_DB_MAX_CONNECTIONS` budgets the shared application pool, including two
persistent LISTEN connections. Cala Jobs owns a separate pool capped at four.
A minimal test caller therefore needs three application slots. Customer queues
admit at most 256 contenders, wait at most five seconds and retain their permit
through the final financial COMMIT. PostgreSQL guards remain authoritative
across processes. No helper checks out another connection while holding a
financial operation's locks.

`OXSUM_CALA_TEST_DATABASE_URL` and `OXSUM_CALA_ADAPTER_TEST_DATABASE_URL` select
fresh retained PostgreSQL foundation/adapter fixtures. Missing URLs mean skipped
database execution, not a successful accounting gate. The optional
`OXSUM_CALA_CONSUMER_FIXTURE_DIR` and `OXSUM_CALA_EVIDENCE_FIXTURE_DIR` capture real
bill/evidence exports with create-new file semantics for the offline consumer.
`BASELINE_DATABASE_URL`, `OXSUM_BASELINE_EVENTS` and `OXSUM_BASELINE_PAUSE_STAGE`
are local harness controls; leave them unset for ordinary serving. Phase capture
writes UUIDs and stage names; a configured fault pause deliberately blocks its
selected boundary until the supervising test kills the process.

## Cala process acceptance tools

Build the example and production binary in separate locked invocations in the
shared target before rehearsal. Combining them unifies dev-dependency features
into the production binary. For frozen screening use `--release`, set the exact
`OXSUM_GIT_SHA` for each invocation, copy both outputs and record their hashes:

```bash
cargo build --release --locked -p oxsum-server --example cala_integration
cargo build --release --locked -p oxsum-server --bin oxsum
```

The example accepts an explicit JSON workload and `seed`, `run`, `fault`,
`processes` or `payments`; it creates a new
`oxsum_cala_integration_*` database and refuses reuse. `seed` records complete
catalog snapshots at 10/100/1,000 fully funded customers. The private credentials
file contains synthetic keys and must stay outside Git.

Run each command under `python3 scripts/cala-guard.py --output <new-run-dir>
--container oxsum-postgres-1 --wall-seconds <finite-bound> -- <runner> <command>
<workload.json>`. Before spawning any database preparation, the supervisor
requires the existing container's Docker health to be healthy, a successful TCP
`SELECT 1`, and readable VM/cgroup/disk resources. An unavailable readiness or
resource probe records a stopped preflight (exit 75), never a measured window.
`python3 scripts/test_cala_guard.py` checks these refusal paths without a database.
The independent supervisor samples every three seconds and stops its owned
process group at the agreed VM/cgroup/disk/OOM/missed-sample
bounds. A stop retains the database and every artifact. No build runs alongside
measurement. The runner's additional SQL/metrics samples are observations, not
the safety authority. Production 30-minute hold expiry, 60-second operation lease
and accepted 900-second provider evidence window are preserved.

A bare raw Wallet hold without priced request/model facts expires as an explicit
`raw-hold-expiry` source event with zero charge. It does not invent a served
request or usage row. Priced gateway/metering recovery retains pinned facts and
its existing policy. Migration alone opens one additional dedicated lock session;
serving budgets two Cala LISTEN slots in the application pool plus the separate
Jobs pool (maximum four connections).

Cala lifecycle role and backup/restore tests invoke the PostgreSQL client tools
inside `OXSUM_CALA_TEST_CONTAINER` (default `oxsum-postgres-1`). CI supplies its
actual PostgreSQL service container ID. This is test tooling only; the selected
container must host the isolated database from the test URL.

The frozen matrix is driven by `scripts/cala-screening.py freeze` / `run`; the
read-only `scripts/cala-screening-report.py` reports retained case status and
comparison thresholds. Financial failures and unequal successful outcomes take
precedence over measurement noise; noise only makes otherwise correct pairs
inconclusive. `python3 scripts/test_cala_screening_report.py` checks that boundary
without a database, and CI runs it alongside the resource-guard tests.
Failed/stopped or interrupted cases require diagnosis and a new manifest, never
overwritten evidence. See the
[P4 report](cala-integration/p4-report.md) for the exact artifact identities,
blocked 2026-11-30 preflight, and continuation commands. Health, SQL and resource
readiness must pass together before any new persistent preparation.

## Agentgateway data-plane conformance

Install the checksum-pinned v1.8.0 binary with `python3 scripts/agentgateway.py install`.
An explicit `DATABASE_URL` is required for `python3 scripts/agentgateway.py test`
and `test-config`. Both run real Agentgateway processes, production ExtProc and
isolated PostgreSQL/Cala databases. `test-config` also includes compiler library
checks. `--binary` selects a checksum-matching executable; `--archive` uses a
prebuilt nextest archive. Python 3.11+ is required.

Ordinary financial integration tests now dispatch paid calls through the same
real data plane using a test-only entry adapter. Install the binary first or set
`OXSUM_AGENTGATEWAY_BIN` to its absolute path; CI installs it before each shard.
The adapter contains no billing or translation logic. Tests of management-only
handlers can continue to use the ordinary Axum application directly.

ExtProc shares one idle deadline and one absolute deadline across an admitted
exchange. `OXSUM_GATEWAY_IDLE_SECS` defaults to 120 and
`OXSUM_GATEWAY_TOTAL_SECS` to 1800; both are positive and idle cannot exceed total.
The old processor profiles, Rig encoder, chat-relay flag and comparison runner
are retired. Their historical evidence remains under `examples/agentgateway/`;
use the current compiler/ExtProc settings below for serving.

## Agentgateway configuration compiler and ExtProc

The compiler publishes native proxy configuration while ExtProc admits and settles
paid calls directly through core/Cala. [The Phase 1 runbook](roadmap/agentgateway-dataplane/PHASE-1.md)
records the initial publication design; current settings and operational boundaries
are specified here and in the phases 2–4 review report.
The compiler restricts automatic retries to GET/HEAD because v1.8.0 otherwise
replays ambiguous transport failures as well as the configured response codes.

Docker Desktop is not required. On the Kiri development host, first run
`kiri engine status`; if stopped run `kiri engine start`, then
`/Users/yao/.kiri/bin/docker compose up -d`. `docker compose` remains the deployment
interface. Install the verified native executable with `python3
scripts/agentgateway.py install`; `install --platform linux-arm64` or
`--platform linux-amd64` installs the matching container executable. Standard Compose builds fetch and verify the binary directly. For offline builds,
pass that installation directory as the `agentgateway-binaries` named context;
see the quickstart install guide.

The required configuration file, binary, listener, processor address and token
settings must be supplied together. The internal listener has a private default. An absent group leaves
the worker disabled. `DATABASE_URL` and `OXSUM_SECRET_KEY` retain their existing
meanings. Retired `OXSUM_PROCESSOR_*` settings no longer configure a service.

| Variable | Meaning |
| --- | --- |
| `OXSUM_GATEWAY_CONFIG_FILE` | Absolute generated JSON path; its existing parent must have mode 0700. |
| `OXSUM_GATEWAY_CONFIG_BIN` | Absolute checksum-verified Agentgateway v1.8.0 executable used for validation. |
| `OXSUM_GATEWAY_CONFIG_LISTENER` | Public financial ingress; may bind `0.0.0.0:18080`. |
| `OXSUM_GATEWAY_CONFIG_INTERNAL_ADDR` | Private loopback LLM hop in the same proxy. Defaults to `127.0.0.1` on the ingress port plus one. Must differ from ingress and processor. |
| `OXSUM_GATEWAY_CONFIG_PROCESSOR_ADDR` | Separate loopback ExtProc v2 socket, such as `127.0.0.1:18095`. |
| `OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN` | Dedicated random alphanumeric gRPC token, at least 32 characters. |

`oxsum --gateway-config-sync` runs only configuration synchronization against an
already migrated database; normal serving can host the worker with the same
settings. Neither path runs DDL. The worker holds one extra database connection
for LISTEN, takes repeatable-read snapshots, and reconciles every two seconds.
`python3 scripts/agentgateway.py test-config` requires an explicit `DATABASE_URL`,
verifies the binary checksum, and executes the library and aggregate integration
cases including the real-process tests. Test-only `OXSUM_GATEWAY_CONFIG_SAMPLE`
optionally writes a synthetic generated sample to an absolute path. Never use a
live configuration path for that test output.

## Direct financial conformance

With an explicit disposable PostgreSQL `DATABASE_URL`, run
`python3 scripts/agentgateway.py test` for the real-process direct ExtProc suite.
`test-config` runs the same tests plus library publication validation; set
`OXSUM_GATEWAY_CONFIG_SAMPLE` to regenerate the synthetic configuration example.
Both commands verify the pinned binary checksum. The old Rig runner flag is
retired. Filtered tests are reported separately from executed process tests.

The compiler can bind a public ingress such as `0.0.0.0:18080`. The authenticated
processor and inner LLM listener remain loopback-only. Set
`OXSUM_GATEWAY_CONFIG_INTERNAL_ADDR` explicitly for deployment; its default uses
a distinct adjacent ingress port. Network egress policy remains the operator's
responsibility: Agentgateway owns supplier connections and oxsum's legacy DNS
pinning transport is not on this path. See `docs/unsupported.md` for the tested
protocol matrix and refusal boundaries.

## Gateway operations

Set `OXSUM_GATEWAY_STATS_ADDR=127.0.0.1:18096` to compile the private Prometheus
listener and enable sanitized aggregation at `/api/v1/admin/gateway/health`.
The address must differ from ingress, inner LLM and processor sockets. Metrics
are unavailable on read failure, never replaced by invented zeroes.
`OXSUM_GATEWAY_PROBE_SECS` defaults to 60 (30..3600). With the gateway publisher
running, a worker probes model catalog GET endpoints in bounded batches; the
operator may also POST `{model?: string}` to `/api/v1/admin/channels/{name}/probe`.
Catalog latency is not inference latency. Repeated probes are limited to once
per credential/model per 30 seconds across processes. Bad keys are disabled with
a durable alert; only explicit operator reactivation clears their quarantine.

## Quickstart deployment commands (#1313)

`scripts/quickstart.sh --owner-email owner@example.com [--public-url https://wallet.example.com]`
creates a private `deploy/.env`, builds the quickstart profile and waits for
readiness. It requires Docker Compose and Python 3. `scripts/quickstart-env.py`
uses OS randomness without shell-evaluating input; existing secrets are preserved.
`python3 -m unittest discover -s scripts -p test_quickstart.py` checks this helper.

`oxsum --migrate-only --provision-runtime-role` additionally reads
`OXSUM_RUNTIME_DB_USER` (default `oxsum_runtime`) and required
`OXSUM_RUNTIME_DB_PASSWORD`. Only that explicit migration command provisions
roles. `OXSUM_RUNTIME_DATABASE_URL` takes precedence over `DATABASE_URL` for
serving and `setup-link`. `oxsum setup-link [--email owner@example.com]` uses
`OXSUM_OWNER_EMAIL` when no flag is supplied and requires `OXSUM_PUBLIC_URL`.
Automatic first-boot issuance defaults on with `OXSUM_AUTO_SETUP_LINK=true`,
requires the owner email, and happens only before any setup token has existed.
CLI tokens expire in 15 minutes; administrator HTTP tokens remain 30 minutes.

`cargo nextest run -p oxsum-server --test server -E 'test(/^db_bootstrap::/)'`
runs the actual binary against isolated scratch databases, verifies the runtime
login's privileges, and tests setup expiry, wrong-email refusal and replay.

## Commercial-v2 local acceptance

For the full deployment path and environment families, see
[self-hosted installation](self-hosted-install.md#source-build-quickstart-and-initial-owner-link)
and [payment rails](rails.md). `scripts/quickstart.sh --owner-email owner@example.com`
builds the local images and provisions the migration/runtime split; add
`--public-url https://wallet.example.com` for an explicitly configured origin.
Validate with `docker compose --env-file deploy/.env -f deploy/docker-compose.quickstart.yml config --quiet`
and `python3 scripts/test_quickstart.py`. Protect generated `deploy/.env` and
setup-link logs. Docker Compose does not apply the documented host egress firewall.

The closeout gate includes audit, workspace strict Clippy, WASM, generated contract
checks, Agentgateway config/process suites, focused crate nextest and a disposable
Compose journey. Cargo does not accept `--lib --doc` together: run
`cargo test --locked --workspace --lib` and `cargo test --locked --workspace --doc`
as separate commands. For database-backed tests, configure the existing dev
PostgreSQL; never point a test harness at the quickstart or production database.
Results and remaining external gates are recorded in
[commercial-v2 closeout evidence](roadmap/operator-launch/evidence/commercial-v2-closeout.md).
