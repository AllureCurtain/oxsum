# Accounting evidence v1 encoding

Current Cala gateway and exports use this protocol. Integration acceptance is
tracked separately; a wire contract is not a readiness claim. OpenAPI defines
`AccountingEvidenceRecord` and `AccountingEvidenceProof`. No old Entry decoder
may interpret this record as a doubleentry accounting entry.

`protocol` is exactly `oxsum/accounting-evidence/v1`. Hashing is SHA-256 over
`u64_le(domain UTF-8 byte length) || domain UTF-8 || canonical record bytes`.
Merkle leaves and nodes reuse the established doubleentry pure Merkle domain
functions (BLAKE3); the record digest is a 32-byte opaque leaf payload. These
are distinct layers, not an implicit change to the legacy record digest.

Canonical values use `CanonicalWriter`: fixed-width little-endian integers,
raw 16-byte UUIDs, raw 32-byte hashes, UTF-8 strings prefixed with a u64 byte
length, sequences prefixed with a u64 count, and options as one byte (0 absent,
1 present) followed by the payload. No unordered JSON object is hashed.

Field order:

1. Protocol string, u16 protocol version (=1), deployment UUID, Business UUID,
   customer UUID, u64 generation, event UUID, u64 position, u8 event-kind tag,
   i32 booking day (days since 1970-01-01), i64 recorded Unix microseconds.
2. Source kind string, source UUID, action string, u64 revision, fingerprint hash.
3. Payload schema u8 tag, u16 payload version, exact canonical-artifact digest.
4. Transaction sequence: journal UUID, transaction UUID, template-code string,
   template digest, entry sequence. Each entry is entry UUID, u32 ordinal,
   account UUID, u8 purpose, u8 owner, unit string, u8 layer, u8 direction,
   i64 positive integer minor units.
5. Reference sequence: u8 kind, UUID, digest, i64 reserved, i64 released,
   i64 charged, optional u8 purpose.

Tags start at zero, in these fixed orders:

| Type | Order |
| --- | --- |
| Event | financial, zeroClosure, usageAnchor, reportMarker, statementMarker, manifestMarker, periodSeal, zeroAdmission |
| Purpose | Wallet, Bonus, Promo, PromoExpiry, CreditLine, CreditFacility, Cash, Usage, Adjustments, Receivables, PlanFees, Discounts, UnearnedPlanFees, RefundPayable |
| Owner | customer, business |
| Layer | settled, pending, encumbrance |
| Direction | debit, credit |
| Payload | settlement, financialSource, usageAnchor, usageReport, statement, evidenceManifest, periodSeal |
| Reference | hold, promoLot, subscription, operation, attempt, terms, usage, correction, artifact |

Transactions sort by UUID bytes. Entries follow actual Cala dense one-based
sequence numbers; IDs cannot repeat across transactions. References sort by
(kind tag, UUID bytes, optional purpose tag), with duplicates refused. The
purpose disambiguates the per-pool allocations of one hold; absent sorts before
present. The supported settlement
payload versions are 2–15; statement and evidenceManifest are 1–2; the new
source/anchor/report/seal canonical artifacts are version 1. Each producer must
provide the corresponding immutable canonical artifact; a record digest alone
does not verify the artifact's arithmetic. Unknown versions fail unsupported.

A financial event has actual transactions. An evidence-only event has an empty
transaction list and no invented transaction/entry UUID. The verifier checks
scope/origin, positive exact amounts, ownership, stable account-purpose binding,
complete ordered entries and checked per-layer conservation. Cross-record source
bounds and balance completeness require the full covered history. No claim of
provider truth, external payment finality or client delivery is added.

The origin is `oxsum/accounting/<deployment>/<business>/<customer>/<generation>`.
A fresh database receives a fresh deployment/generation; restarting a tree under
an old origin is forbidden. The shared store uses `2n-popcount(n)` completed
Merkle nodes and an O(log n) frontier; rollback removes the record, nodes and
position together. A period marker commits the pre-marker prefix and checkpoint.

The independent Python zero-closure vector is retained under
`crates/verify/tests/fixtures/accounting/`: 268 canonical bytes, SHA-256
`3b866df4b91d800106210f834e99ced3044310babba82c49c3e5fea2509ac89f`.
Native tests compare exact bytes and digest; WASM exports the identical pure
verification function. Browser and packed-consumer execution are recorded in the integration validation evidence.

The independent settlement vector exercises both pending and settled layers,
six actual entries, two original pool references under one hold and one
nonmonetary operation reference: 1,031 bytes, SHA-256
`7f76cc5054abb8b31797692fd00ad6fabe0adc7365020f5b95123daf75003d45`.
Regenerate both vectors with `python3 scripts/cala-evidence-vectors.py`; this
stdlib encoder is independent of the Rust implementation.

`zeroAdmission` (tag 7) records an entitlement-only admission without a monetary
transaction. Its subsequent `zeroClosure` remains a separate immutable event.

The `EvidenceEvent` envelope serializes `{protocol, record, facts}`. `protocol`
must be `oxsum/accounting-evidence/v1`; an old entry decoder cannot interpret it.
Facts use their own `oxsum/accounting-business-facts/v1` hash domain. Encoding
starts with the domain, u16 version, source key and exact description strings.
It then encodes actor, correlation, document identifier, source and kind in that
order as u8 presence plus a string; document hash as u8 presence plus 32 fixed
bytes; value day and original booking day as u8 presence plus i64; and reversal
event as u8 presence plus 16 UUID bytes. Day values are signed Unix days.
A document hash requires its identifier; a reversal requires its original day.
The record commits this entire digest. Billing descriptions retain their
existing versioned arithmetic and attribution. Verification compares the actual
settled Usage amount to the billed monetary share after subscription coverage.

## Complete history and period exports

Authenticated owner/admin account-wide routes export `/org/accounting-periods`,
`/org/accounting-periods/{period}` and bounded `/org/accounting-events` pages.
A page fixes `size`, begins at `start` and contains at most 256 full events with
inclusion proofs at one head. Consumers check continuity, exact origin, dense
positions and all pages through the fixed head. Scoped application credentials
cannot use these account-wide routes to enumerate unrelated evidence.

A `PeriodExport` binds the original seal, its evidence-only marker, a consistency
proof from the covered prefix and the later committed head. `verifyAccountingPeriod`
without history verifies an attested checkpoint only. With every covered record
from genesis, or an independently trusted prior checkpoint plus the exact
continuation, it recomputes per-account/layer balances and checks the seal.
Funding, grants and zero events belong to that history. Selected bill proofs
cannot establish a complete balance. Unknown protocol versions fail closed;
legacy artifacts are decoded only by the explicit isolated legacy decoder.
