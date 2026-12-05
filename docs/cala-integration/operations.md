# Cala candidate operations

This candidate is a fresh-database integration. It does not convert an existing
deployment, authorize deployment, or establish release readiness. Acceptance
evidence and unresolved gates live beside the final plan. Keep the existing
database, credentials, experiment records and binaries separate.

## Initialize and serve

1. Create a new isolated database owned by the migration role. Do not point an
   old binary or worker at it. Save the exact binary/lockfile identity.
2. Run `oxsum --migrate-only` with that owner's `DATABASE_URL`. This runs Cala's
   pinned official migrations, oxsum's versioned shared migrations and immutable
   chart/template/control initialization. It exits without serving or workers.
3. Create a separate login with `NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT
   NOBYPASSRLS`, no role memberships and no database/schema/table ownership.
   Set its password through a protected operator session (`\password` in psql),
   rather than writing credentials into a shell command or Git.
4. As the owner, grant the tested runtime permissions:

   ```bash
   psql "$MIGRATION_DATABASE_URL" -X -v ON_ERROR_STOP=1 \
     -v runtime_role=oxsum_runtime -f scripts/accounting-runtime-role.sql
   ```

   The script revokes schema creation and grants existing object access. Runtime
   cannot alter deployment identity, journal definitions, templates or global
   velocity controls. Reapply after an intentional migration or restore; do not
   grant ownership or broad role inheritance to make a refusal disappear.
5. Set the serving process's `DATABASE_URL` to the runtime login and start the
   same binary. Startup checks schema, layout/generation, explicit credit unit,
   journal and frozen template compatibility before listeners or workers.
   Legacy/incompatible storage fails instead of creating another ledger.

The Compose profile uses `POSTGRES_*` for its privileged migrator and requires
`OXSUM_RUNTIME_DATABASE_URL` for serving. Provision the runtime role and grants
between migration and first serving start. The quickstart profile automates this
with `oxsum --migrate-only --provision-runtime-role`, `OXSUM_RUNTIME_DB_USER` and
`OXSUM_RUNTIME_DB_PASSWORD`; it executes the same grant policy and refuses
privileged existing roles. Compose clears the migration password
from the serving container's inherited environment. No `latest` image fallback
or candidate promotion is introduced.

One process owns one Accounting/Jobs runtime. Its application pool includes two
persistent LISTEN connections; Jobs has a separate pool capped at four. During
migration only, one dedicated connection holds the session migration lock across
engine/application migrations and immutable initialization; waiters do not occupy
the caller pool needed by listeners. Budget that additional migration connection.
Customer
provisioning creates account/control-attachment/mapping/evidence rows, never new
schemas, tables, indexes, sequences, triggers, policies or partition families.
The trusted backend enforces scoped repositories and immutable mappings. This is
not customer RLS over Cala tables and customers receive no direct SQL access.

## Backup, restore and rollback

Use `scripts/backup.sh` and `scripts/restore.sh` with the matching candidate
scripts. Version-3 backup manifests recognize the Cala layout, snapshot the
whole database consistently, and retain relation counts plus hashes covering
deployment identity, mappings, Cala entries/balances, effects, operation state,
reservations and evidence roots. Legacy version-2 manifests remain readable by
the explicit legacy path; a legacy dump is not converted into Cala history.

Protect signing keys, provider credential sealing keys and configuration
separately. They are not made recoverable by a database dump. Restore only into
a new target and verify the manifest before allowing any worker to run. Reapply
runtime grants, run compatibility checks, compare balances and frozen exports,
then resume pending jobs/outbox deliveries idempotently. A missing notification
does not authorize replaying money or a provider call.

The retained restore test checks a pending hold and durable operation as well as
actual entries, balances, evidence roots and a byte-identical period export. It
closes the pending source only in the restored copy and verifies the original
database remains unchanged. The replay guard remains the original source ID.

After candidate writes, financial rollback means restoring a consistent candidate
backup or fixing forward. Switching back to the old database selects stale,
separate history. Do not reset tables, truncate engine history, run the legacy
development reset, or run an old binary on this database. Stop all replicas and
workers before a schema change; mixed-generation rolling upgrades are unsupported.

## Retention and measurement

Retain authoritative Cala events/entries, balance/velocity history, source effects,
reservations, canonical proof records/nodes/checkpoints and operation identities.
Only a separately documented and tested rebuildable projection may be cleaned.
There is no customer partitioning or benchmark-only history truncation.

The integration's structural, whole/SSE smoke, fault and bounded screening runs
use their own databases and create-new artifacts. Their resource guard and exact
workload are frozen before execution. Failed or resource-stopped runs remain
evidence; they do not count as accepted measurements. Formal repeated performance
and release exact-SHA/image gates remain separate from this branch delivery.


## Retained local PostgreSQL startup recovery (2026-11-30)

The original `oxsum-postgres-1` / `oxsum_pgdata` could not start with its unchanged
1 GiB `/dev/shm`: restoring the 612,038,003-byte `pg_stat/pgstat.stat` snapshot
exhausted shared memory. Initial `/dev/shm` was empty, so deleting stale shared
memory segments was not a supported diagnosis. A read-only volume inspection
confirmed a clean database shutdown and the large cumulative-statistics file.

While PostgreSQL was stopped, copy and hash that exact statistics file into the
protected experiment evidence, then retain it under an unused off-path name in
the same volume. In this local recovery the name was
`pg_stat/pgstat.stat.retained-20261130`; both copies have SHA-256
`4077d4f0331e807a86860399d40e2cbaaee345a90aeb92f1ad907a83957d17e6`.
Starting the same container then passed Docker health and TCP SQL; all 4,012
database entries remained visible. No data/WAL directories, databases, volumes,
credentials or resource limits were changed. Do not run a second PostgreSQL
server against a mounted live volume or treat a statistics-only snapshot as a
financial backup.

This action restarts cumulative monitoring counters. Preserve that boundary in
new measurement manifests; do not compare new counters to pre-recovery cumulative
values or relabel prior attempts. Retain the old snapshot for inspection, and do
not restore it over an active server. Independent financial reconciliation uses
authoritative stored entries/evidence, not these monitoring counters. This is a
record of the diagnosed local recovery, not a routine cleanup or deployment step.
