# Cala/Agentgateway rehearsal tools — 2026-12-08

Refs #1332, #740, #744 and J16. Branch `fix/artifact-rehearsal` starts from
main `0bbf2f05`; the merge hold remains in effect.

The maintained recovery/provider helpers now migrate their own scratch database,
start pinned Agentgateway and private processor/config listeners alongside oxsum,
wait for models through a read-only catalog, and use the separate inference URL.
Shutdown stops gateway ingress before its processor. Startup failures reap the
owned server too. This reuses the identical local gateway helper introduced in
pending #1330 so either focused PR remains runnable from main.

Cala exports bind retained customer, origin, entry hash and signing key. The
customer sale proof is required; private wholesale proof is optional and checked
when present by the offline consumer. Legacy financial conversion is refused.
The real allowance path resolves via the Git common directory across worktrees;
fixture mode creates a separate journal and never reads the real credential.

## Executed artifacts and results

- Current native Rust source: main `0bbf2f056eca67256e9553b0bc6fff1884ebcd77`.
  Built with `cargo build --locked -p oxsum-server --bin oxsum` and its exact
  `OXSUM_GIT_SHA`; tool/example edits do not alter these binary sources.
- Earlier/rollback source: clean `git archive` of
  `342dc3c79caedc5f3264eb9eedd68a09551592d0`, built with the same command and
  its actual SHA. Both artifacts use schema `0157_evm_crypto_rail`.
  This is a compatible same-schema application upgrade/rollback, not a claimed
  schema migration advance. The old artifact is deliberately reused for rollback.
- Binary, SDK and gateway identities are retained in the [recovery report](artifact-rehearsal-20261208/recovery.json)
  and [provider fixture report](artifact-rehearsal-20261208/provider-fixture.json).
- Whole/SSE calls each charged exactly 34 minor units, left no reservation and
  passed offline positive/negative checks. The new fixture journal records two
  attempts; its synthetic CNY values are not real expenditure.
- Two isolated PostgreSQL 17 containers completed provisioning, live-stream
  SIGTERM drain (301 ms), upgrade readiness (2,022 ms migration-command elapsed),
  snapshot-bound Cala backup/restore, retained old proof, a new restored call and
  compatible rollback. Six total supplier fixture attempts settled once each.
  The primary customer ended at 99,999,830 available minor units, zero reserved;
  the second customer's balance remained unchanged after its one call.
- Three original/restored proof sets passed the packed offline verifier, including
  altered-input rejections and zero fetches. Verification transcripts are beside
  the machine-readable reports. Owned containers/processes and provider scratch
  database were removed after completion.
- Eight recovery boundary tests and fifteen durable provider budget/relay tests
  passed. Pinned formatting and whitespace validation passed.

These are native macOS development-artifact exercises with synthetic suppliers
and funds. They are not Linux candidate image certification, representative-data
RPO/RTO, external payment/provider evidence, or a legacy-ledger conversion. The
original DeepSeek allowance remains exhausted. Exact merged-candidate J16 and
external gates stay open; no merge or publication was performed.
