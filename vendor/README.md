# Pinned accounting dependency patches

These directories preserve the crates.io distributions and per-file upstream
SHA-256 manifests. `.cargo_vcs_info.json` retains the upstream commit and source
subdirectory. Root Cargo.lock pins the resolved graph; no patch is published
or sent upstream by this task.

| Package | Version | Narrow patch |
| --- | --- | --- |
| cala-ledger-core-types | 0.37.0 | Static OxsumCreditMinor variant/code; parse/code conversion; custom-unit tests; complete optional schema type features |
| cala-ledger | 0.37.0 | Package-local SQLx chrono/rust_decimal macro preference |
| job | 0.21.0 | Same macro preference |
| obix | 0.21.1 | Same macro preference; recursion_limit=256 after reproducing both release layout overflows; explicit release of process-local joinable registrations |

Each vendor manifest declares its own workspace for correct SQLx metadata lookup
inside oxsum's nested worktree layout. SQLx's `sqlx-toml` feature is explicit at
the root. Original source hashes distinguish the distribution from our patches.
Upstream Apache-2.0 license metadata is retained. Cala license text was fetched from its pinned revision. Obix does not include a license file at its pinned revision; `obix/LICENSE` supplies the standard Apache-2.0 terms from the job distribution, consistent with its declared SPDX license.

Revalidate on any Cala, job, obix, SQLx or compiler upgrade. Remove macro-preference
patches when upstream packages declare the compatible preference. Remove the
custom-unit patch only after upstream provides the same explicit static unit
semantics; never silently alias the unit. The experiment's recursion-limit patch was reproduced in this production graph
and retained as the same one-attribute source change. Revalidate/remove it when
release builds of the unpatched version succeed.

The `obix::Outbox::release_joinable_registrations` patch breaks the strong
reference cycle between a joinable registration and Jobs' unstarted registry.
The adapter calls it when the last owned Accounting facade is dropped, including
a migration-only initializer. It clears only in-memory registrations; durable
jobs, effects and checkpoints are retained. Revalidate/remove it when upstream
supports owned teardown without this cycle. Runtime shutdown drains Jobs before
dropping the adapter. The job crate also owns a fixed four-connection internal
poller pool per process; this is included in the deployment connection budget.
