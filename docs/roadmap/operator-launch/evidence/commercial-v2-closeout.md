# Commercial-v2 backend closeout

Date: 2026-12-06. Scope: PRs #1314–#1318 plus documentation and local
acceptance in #1319. This records backend delivery, not public release promotion,
provider/payment certification or the separate portal redesign.

## Source and artifact identity

- PR #1318 final source: `0f99dfe8944acbdb9cb27b47e11f62af1d325e12`.
- Merged main / PR-6 base: `569211aa0c63c5d3b113384697e6d03b67da2515`.
  Its tree matches the tested PR #1318 source.
- Closeout test-isolation commit: `0d030658`; subsequent documentation edits
  do not change the tested Rust or schema.
- Source-built quickstart oxsum image ID:
  `sha256:ab9cf5758c58b029f318340503d4d35a05c9ed216a02de924055ae8c01431324`.
- Runtime reported version `0.1.0`, schema `0157_evm_crypto_rail`, git SHA
  `unknown`. The checkout SHA above records build input; the runtime did not
  attest that SHA. This local image is not a registry promotion receipt.
- PR #1318 CI: [run 47617121409](https://github.com/AllureCurtain/oxsum/actions/runs/47617121409),
  all fast checks, four integration shards, test-extras, Solana e2e and heavy-tier
  passed. [Audit run 47617121388](https://github.com/AllureCurtain/oxsum/actions/runs/47617121388)
  passed. No failed-job rerun was needed for this final head.

## Local acceptance

All database-backed commands use disposable testkit databases on local
PostgreSQL. The Compose journey uses a separate disposable project. Secrets,
setup tokens, generated redemption/key material and raw provider data are not
included in this record.

| Gate | Observed result and scope |
| --- | --- |
| `scripts/fmt-check.sh` | Passed on PR #1318 and the closeout changes. |
| `cargo audit` | Exit 0 on the unchanged final lockfile; six allowed warnings remain (below). |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | Passed on PR #1318. Core all-targets rerun after the test-only isolation change is recorded below. |
| `cargo check -p oxsum-verify --target wasm32-unknown-unknown --features wasm` | Passed; verifier code/dependencies unchanged in closeout. |
| `npm --prefix web run codegen` and `npm --prefix web run test:contract` | Passed; 17 contract/locale tests, regenerated schema has no diff. |
| `cargo test --locked --workspace --doc` | Passed: 29 passed, 5 explicitly ignored examples. |
| Shared-process lifecycle module | Passed: all 6 tests in one process, including restore, runtime role, incompatible startup and registry concurrency. |
| Shared-process reconciliation module | Passed: 57 tests with `--test-threads=1`, including all four previously contaminated captures. |
| `cargo test --locked --workspace --lib` | Passed: 1,010 tests, one ignored, after both fixture-isolation repairs with local PostgreSQL enabled. |
| `cargo clippy --locked -p oxsum-core --all-targets -- -D warnings` | Passed after both fixture-isolation repairs. |
| `python3 scripts/agentgateway.py test-config` | Passed: 29 selected tests. |
| `python3 scripts/agentgateway.py test` | Passed: 27 real-process tests. |
| `cargo nextest run --locked -p oxsum-core -p oxsum-integrations -p oxsum-server` | Core/integrations completed (1,221 tests); initial run reached 1,587 passing tests before a working-directory removal interrupted server execution. Server completion is recorded below. |
| `cargo nextest run --locked -p oxsum-server` | Passed: 922 tests, 32 skipped by configured filters; completes the interrupted combined run. |
| Compose configuration and quickstart environment checks | Passed: `config --quiet`, two quickstart environment tests, `check-config.sh` and `check-secrets.sh`; repeated after the environment documentation edits. |
| Fresh quickstart journey and SIGTERM | Passed as detailed below. |

Cargo does not combine `--lib` and `--doc`; those gates ran separately.
Unchanged-code results are reused under the repository's validation-scope rule.
Closeout changes production documentation/configuration examples and test
fixture isolation, not production Rust, migrations, OpenAPI or handwritten React.

The audit warnings were unmaintained `astral-tokio-tar` (RUSTSEC-2026-0440),
unmaintained `chrono` (RUSTSEC-2026-0543), the `parquet` encrypted Bloom-filter
warning (RUSTSEC-2026-0595), and yanked versions of `pin-project-lite`, `printpdf`
and `sha2`. Exit 0 is not a claim of an empty advisory report. The k256 upgrade
removed the elliptic-curve advisory RUSTSEC-2026-0387 without adding an audit ignore.

### Acceptance repairs

PR #1318 review found NOWPayments could fulfill an intermediate `confirmed`
event or skip underpayment comparison when payment amounts were absent or
invalid. The final head requires `finished` plus valid positive exact amounts;
precision outside the supported integer representation is refused. Regression
coverage includes intermediate callbacks, malformed amounts, precision loss,
underpayment and exactly-once final fulfillment.

The full local library run exposed four failures in business-wide financial
reconciliation. A preceding limit test retained 10,001 immutable statement lines
in the module's shared database. It correctly exceeded the source bound, then
contaminated later business captures. The closeout moves that one fixture to its
own testkit database and setup cache. Production limits and financial records
are unchanged. Running the entire module in one process proves the isolation.

A subsequent full run exposed the same isolation class in lifecycle acceptance:
the intentional incompatible-startup fixture creates a legacy schema in a
shared database, causing unrelated restore/registry tests to fail migration.
Lifecycle fixtures now have distinct testkit databases, including separate
restore and runtime-role worlds. This also keeps whole-database snapshot tests
independent of concurrent lifecycle mutations. Production readiness checks remain
unchanged.

The initial nextest run stopped because `gh pr merge --delete-branch` removed
the merged worktree while nextest still used it as its child working directory.
The reported failure was `error spawning child process: No such file or directory`,
not a test assertion. The affected server suites are rerun from the new worktree;
the interruption is not represented as a passing full command.

## Disposable Compose journey

The source quickstart created PostgreSQL, oxsum and Agentgateway plus the
migration/runtime-role and gateway-init one-shot services. `/readyz` returned
200. Its first-boot invitation initialized an email-bound Owner; login and
Business context selection succeeded. The setup CLI's one-use/replay and runtime
role boundaries are additionally covered by the server suites.

A local HTTP provider fixture was attached to the oxsum network namespace.
The exercise created a channel/model, previewed a 1.2x supplier markup, published
an immutable sale version, and explicitly scheduled it as default. Disposable
manual fixture funding supplied 10,000,000 wallet minor units; no external funds
or model provider were used.

For 100 input and 50 output tokens, configured supplier rates were 500,000 and
1,000,000 per million; derived sale rates were 600,000 and 1,200,000. A request
with sufficient reservation settled at exactly:

| Quantity | Integer minor units |
| --- | ---: |
| Customer revenue | 120 |
| Supplier cost | 100 |
| Gross margin | 20 |
| Open hold after settlement | 0 |

An earlier fixture response reported usage beyond the reserved estimate; oxsum
correctly capped that customer's charge at 90 while retaining supplier cost 100.
An initial gateway configuration/reload refusal charged zero. Final overview
therefore showed three requests, two successes, revenue 210, tracked cost 200,
margin 10, no untracked-cost turns and no open holds. These totals include those
setup observations; the exact successful-call delta above isolates the intended
pricing test.

SIGTERM stopped oxsum and Agentgateway with exit code 0 and no OOM kill. oxsum
logged completed job shutdown acknowledgements. The disposable project,
provider fixture, networks and volumes were removed after recording results.
Host egress-firewall enforcement was documented, not installed or certified on
this shared development host.

## Remaining acceptance boundaries

The operator explicitly excluded the 4-vCPU/8-GiB hardware endurance run.
Real PSP/chain acceptance, current merchant eligibility, external operator pilots,
public deployment and exact-image release promotion retain their existing gates.
NOWPayments multi-entry currency selection is not an enforced allowlist; direct
EVM is watch-only, uses bounded polling and fixed stablecoin parity, and provides
no signing/refund workflow. These limits are documented in [Rails](../../../rails.md).
