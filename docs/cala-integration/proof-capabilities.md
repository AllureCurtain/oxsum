# Cala proof capability and acceptance map

This is the current aggregate implementation map, not the historical planning
inventory. Pure verification lives in `crates/verify`; it has no Cala, SQLx or
PostgreSQL runtime dependency. The authoritative limits remain
[docs/proofs.md](../proofs.md) and the [wire specification](../transparency-log-v1.md).
The validation report links executed evidence separately from code coverage.

| Required capability | Current producer and independent consumer | Behavior/tamper coverage | Precise boundary |
| --- | --- | --- | --- |
| Funding and all monetary effects | `accounting/effects.rs` reads actual Cala entries; `financial_evidence` commits canonical record and Merkle nodes; `verify::accounting::{record,event}` | `accounting::{tests,adapter_tests,commercial_tests}`; independent golden vectors; full funded-history screening oracle | Every actual leg is retained with unit, account, layer, direction, amount and effect identity; requested amounts alone are not proof |
| Zero-money/quota-only closure | `wallet/settle.rs`, `accounting/markers.rs`; explicit `EvidenceEvent` with no transactions | `accounting::tests::unknown_versions_and_fake_zero_transactions_are_refused` in the verifier; quota, metering and task suites | A real operation/evidence event, with no fictional 1-minor marker |
| Bills and receipt inclusion | `wallet/anchors.rs`, `server/routes/bills`; `verify_bundle`, `verify_bill` | `server::bills`, `verify::bundle`; actual Cala packed SDK fixtures | Inclusion/content integrity and supported charge arithmetic; head authentication is a separate check |
| Charge, cache, guardrail, model and actor facts | Canonical immutable business facts in `EvidenceEvent`; existing `verify_charge`, `verify_reason_commitment` and fact parsing | `generative`, gateway policy/cache/guardrail/model suites; altered facts and integer vectors | Recomputes recorded usage/terms, not provider truth or quality |
| Signed heads and append-only consistency | Shared evidence stream/head; `verify_signed_head`, `verify_consistency` | `heads`, native proof suites; retained-head browser tests including changed response/equal head/rotation | Requires retained origin/key/head; does not establish a trustworthy first key |
| Witness cosignatures | Existing witness service over new scoped heads; `verify_witnesses` | `witnesses`; report pinned witness/cosignature test; browser retained trust tests | Proves possession of a pinned key, not organizational independence |
| Price and customer sale terms | Frozen price/sale heads referenced by actual-effect facts; `verify_price_head`, `verify_sale_head` | `price_heads`, `sale_heads`, verifier price/sale tests; every screening charge verifies price binding | Binds the recorded version and customer terms; no fairness or supplier-price claim |
| Usage days and completeness | `usage_daily`, `usage_anchors`, `usage_completeness`; pure day-map/report reconstruction | `usage_daily::{the_anchor_waits_for_an_in_flight_leaf_write,an_open_operation_defers_the_anchor,a_settlement_cannot_book_into_an_anchored_day}`; anchored report and tamper tests | Completeness only for the supplied anchored customer/span; no inference from selected charges |
| Immutable usage reports | `usage_reports` descriptor and marker share FinancialOp; `verify_usage_report` | `server::usage_reports::{a_minted_usage_report_verifies_and_replays,an_anchored_report_proves_its_completeness,report_row_failure_rolls_back_marker_and_retry_keeps_frozen_inputs}` | Report membership/digest/completeness as declared; per-charge arithmetic remains its own check |
| Period seals and balance recomputation | `accounting/periods.rs` exact Cala checkpoint, previous seal and marker; `verify::accounting::{seal,export}` | `accounting::commercial_tests::monthly_checkpoints_cover_complete_history_usage_and_trusted_continuation`; closing-race tests; actual complete-history browser and SDK fixtures; omission/foreign-origin/altered-balance failures | Full covered records from genesis or a trusted prior checkpoint are required; an isolated checkpoint is operator-attested |
| Dense event-page export | Fixed-size scoped `accounting-events` endpoint; pure event-page verifier | Actual native/WASM/browser pages; omission, duplicate/order and wrong-origin checks; all-customer screening history oracle | A page proves its declared contiguous range and head; consumers must fetch the complete required prefix |
| Statements and frozen document anchors | `statements`, `plan_statements`, `application_statements`; `verify_statement_anchor` | Core/server statement suites, paid/unpaid generations and customer authorization | Commits figures and original source effects; it does not authenticate later PDF rendering |
| Recognition, invoices, refunds and corrections | Source-linked facts and actual effects in commercial evidence artifacts; pure evidence verifier | `plan_refund_conservation`, `invoice_corrections`, `plan_usage_corrections`, `statement_review_finance`, `financial_facts`, `financial_reconciliation` | Every referenced official effect must be present; external payment finality is a rail policy |
| Evidence manifests and exact artifacts | `evidence`, atomic publication and immutable bytes; `verify_evidence_bundle` | `evidence_bundles`, `application_evidence_publication`; missing artifact/effect, edited scope/digest, foreign customer/key and original-byte replay | Proves the committed manifest set and documented scope; redacted/private/excluded history stays excluded |
| Native/offline SDK | Public pure verifier; packed `@oxsum/verify` consumer outside repository | `p4-packed-sdk-two.log`, actual Cala bill/manifest/full-history fixtures, network-disabled consumer | No live database or Cala runtime needed; caller retains trusted inputs |
| Browser/WASM | Same Rust verifier compiled to WASM; browser adapter and retained-trust UI | 19 frontend/WASM checks; real Chromium 156, 8/8 actual event/period/page and tamper checks | Same semantic verdict; downloaded verifier and first trust inputs still need independent trust |
| Legacy retained proof decoding | `verify::legacy`, pure doubleentry canonical/Merkle/signature helpers | Existing legacy fixtures and explicit-version refusal | Read-only historical artifacts; no legacy live writer, byte reinterpretation, or old database conversion |

The browser's eight actual WASM checks cover event inclusion, complete funded
period, dense page, omitted history, foreign origin, altered balance, unknown
protocol and altered facts. The packed consumer also verifies real bill and
manifest fixtures. These complement the complete workspace and focused repair
logs; they do not replace source/business concurrency tests.

Payment process evidence uses a local synthetic processor. Its one-POST recovery
oracle establishes oxsum's durable refund identity behavior across process death;
it does not certify Stripe, Solana or external settlement finality. Likewise,
local proof success is not independent witness operation or Linux release-image
certification.
