//! The PostgreSQL backend, exercised against a real database.
//!
//! Every test applies the reference schema to a real PostgreSQL database and
//! runs against it. Nothing is mocked: the constraints, the advisory lock, the
//! deferred triggers, and the concurrency behaviour are the real ones, because
//! those are exactly the parts that cannot be checked any other way.
//!
//! The headline test is [`the_postgres_backend_conforms`], which runs the
//! library's own conformance suite. A backend either passes it or is not a
//! backend.
//!
//! The database is a throwaway container shared by the whole binary, with each
//! test creating its own database inside it. Starting a container per test is
//! both slow and unstable — twenty containers racing for the same daemon is a
//! source of failures that have nothing to do with the code under test.
//!
//! oxsum change (not upstream): with `DOUBLEENTRY_DATABASE_URL` (or
//! `DATABASE_URL`) set — in the environment or in the repo's `.env` — the suite
//! instead creates its scratch databases on the cluster the URL points at and
//! drops each one when its test ends; no Docker needed, no `de_*` residue
//! afterwards (issues #241, #277). When neither is set anywhere, the container
//! behaviour is unchanged and `scripts/clean-testcontainers.sh` sweeps any
//! container the run leaves behind.

#![cfg(feature = "postgres")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use doubleentry::account::AccountRegistry;
use doubleentry::clearing::{Clearing, ClearingId, PostingRef};
use doubleentry::entry::{Draft, LedgerPolicy, SealContext};
use doubleentry::period::{LedgerId, Period, PeriodCalendar, PeriodId, PeriodState};
use doubleentry::storage::postgres::{DEFAULT_SCHEMA, PostgresError, PostgresStore, Sequencing};
use doubleentry::storage::{Cursor, EntryBatch, LedgerStore, PostingCursor};
use doubleentry::{
    AccountId, Amount, BalanceKey, BalanceQuery, Balanced, Currency, Entry, EntryId,
    IdempotencyKey, Layer,
};
use sqlx::postgres::PgPoolOptions;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, ImageExt};
use testcontainers_modules::postgres::Postgres as PostgresImage;
use time::macros::date;

type Eur = Amount<2>;

/// The one cluster this binary uses.
static POSTGRES: tokio::sync::OnceCell<Shared> = tokio::sync::OnceCell::const_new();

/// Where the suite's scratch databases live.
enum Shared {
    /// A throwaway container the binary owns; dropping it stops the database.
    /// Boxed: the external variant is two pointers, the container is not.
    Container {
        _container: Box<ContainerAsync<PostgresImage>>,
        port: u16,
    },
    /// A cluster the developer already runs — oxsum change (not upstream):
    /// `DOUBLEENTRY_DATABASE_URL` (or `DATABASE_URL`) skips the container so
    /// the suite runs without Docker, issue #241. The URL's database is only
    /// read for its server and credentials; every test still gets a scratch
    /// database of its own, dropped when the harness is.
    External { base_url: String },
}

/// `url` with its database path swapped for `database`, keeping scheme,
/// authority, and query string. The path's first `/` after `scheme://`
/// separates the authority from the database name.
fn with_database(url: &str, database: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let authority_end = base.find("://").map_or(0, |i| i + 3);
    let head = match base[authority_end..].find('/') {
        Some(i) => &base[..authority_end + i],
        None => base,
    };
    let mut out = format!("{head}/{database}");
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    out
}

async fn shared() -> &'static Shared {
    POSTGRES
        .get_or_init(|| async {
            // oxsum change (not upstream): a local cluster wins over Docker.
            // `.env` is consulted first, matching oxsum-testkit: a `DATABASE_URL`
            // that only exists there must still skip the container, otherwise
            // every worktree run without exported variables starts one and its
            // teardown is Ryuk's problem (issue #277).
            let _ = dotenvy::dotenv();
            if let Some(url) = std::env::var("DOUBLEENTRY_DATABASE_URL")
                .ok()
                .or_else(|| std::env::var("DATABASE_URL").ok())
            {
                // No pool lives here: `cargo test` runs every test on its own
                // runtime in one process, so a shared pool would answer the
                // next test's queries on a dead runtime ("context is being
                // shutdown"). The URL is runtime-free; each harness builds its
                // own maintenance pool inside its own test's runtime.
                return Shared::External { base_url: url };
            }
            let container = PostgresImage::default()
                .with_tag("17-alpine")
                .start()
                .await
                .expect("postgres container starts");
            let port = container
                .get_host_port_ipv4(5432)
                .await
                .expect("port is mapped");
            Shared::Container {
                _container: Box::new(container),
                port,
            }
        })
        .await
}

/// A private database and a store pointed at it.
struct Harness {
    /// Set when this harness owns its cluster rather than sharing one.
    _owned_container: Option<ContainerAsync<PostgresImage>>,
    /// The connection string, for tests that open a second store.
    url: String,
    /// External mode only: how to drop this harness's scratch database.
    cleanup: Option<(sqlx::PgPool, String)>,
    store: PostgresStore<2>,
    accounts: AccountRegistry,
    calendar: PeriodCalendar,
    policy: LedgerPolicy,
    left: AccountId,
    right: AccountId,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let Some((admin, name)) = self.cleanup.take() else {
            return;
        };
        // The store's pool is still open while `drop` runs, so FORCE the
        // database away — its connections are the store's own, closing the
        // moment the fields below drop.
        //
        // oxsum change (not upstream): spawn the drop on the current handle and
        // move on. Nextest's per-test process is already inside `Drop` when this
        // runs, so a blocking wait would only serialize every harness teardown
        // on the shared cluster's slowest response — under CI's budget that is
        // what pushes the conformance suite over the line (issue #271). What
        // this misses is what the external sweep is for.
        let _ = tokio::runtime::Handle::try_current().map(|handle| {
            handle.spawn(async move {
                // oxsum change (not upstream): SQLx 0.9 requires explicit trust for generated scratch DDL.
                let _ = sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")))
                    .execute(&admin)
                    .await;
            });
        });
    }
}

impl Harness {
    /// A harness on a **dedicated** cluster.
    ///
    /// Deferred sequencing advances on a cluster-wide watermark, so a
    /// transaction held open by an unrelated test — in any database of the same
    /// instance — stalls it. Tests of that mode therefore need their own
    /// instance, which is a consequence of the technique rather than of the
    /// tests.
    ///
    /// External mode prefers a dedicated container when Docker answers — the
    /// isolation is the technique, not the convenience: on a shared cluster a
    /// neighbour's open transaction holds back the deferred watermark, and the
    /// conformance suite reads entries the cluster has not sequenced yet
    /// ("the partly-settled invoice is not open"). Only a Docker-less
    /// environment falls back to a scratch database on the shared cluster —
    /// deferred tests there may still be wrong for the same reason, which the
    /// doc comment on `Shared::External` names as the residual risk of running
    /// the suite without Docker.
    async fn start_isolated() -> Self {
        // Try the dedicated container first even under External: it is the
        // only answer that is actually isolated.
        if let Ok(container) = PostgresImage::default().with_tag("17-alpine").start().await {
            let port = container
                .get_host_port_ipv4(5432)
                .await
                .expect("port is mapped");
            let url = format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres");
            let mut harness = Self::connect(url, "postgres".to_owned(), None).await;
            harness._owned_container = Some(container);
            return harness;
        }
        Self::start().await
    }

    async fn start() -> Self {
        let shared = shared().await;

        // A private database per test: isolation without a container per test.
        // The name is a full v7 uuid, not a counter — nextest spawns a process
        // per test so a process-local counter resets to 0 everywhere, and a
        // short uuid prefix collides inside one millisecond (the timestamp
        // shares its first chars): `de_01a13bda_0` appeared twice in one run.
        // `de_` + 32 hex stays far under the 63-byte identifier limit.
        let name = format!("de_{}", uuid::Uuid::now_v7().simple());
        match shared {
            Shared::Container { port, .. } => {
                let admin = PgPoolOptions::new()
                    .max_connections(1)
                    .connect(&format!(
                        "postgres://postgres:postgres@127.0.0.1:{port}/postgres"
                    ))
                    .await
                    .expect("connects to the maintenance database");
                // oxsum change (not upstream): SQLx 0.9 requires explicit trust for generated scratch DDL.
                sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
                    .execute(&admin)
                    .await
                    .expect("creates a database");
                admin.close().await;
                let url = format!("postgres://postgres:postgres@127.0.0.1:{port}/{name}");
                Self::connect(url, name, None).await
            }
            Shared::External { base_url } => {
                // The shared cluster serializes concurrent CREATE/DROP
                // DATABASE on its catalog locks while the workspace suite
                // races it — sqlx's 30s acquire timeout misreads that queue as
                // a dead pool, so the maintenance pool waits the way a
                // `pg_sleep` test waits: patiently. One connection suffices:
                // this harness's only catalog work is the create and the drop.
                let admin = sqlx::postgres::PgPoolOptions::new()
                    .max_connections(1)
                    .acquire_timeout(std::time::Duration::from_secs(120))
                    .connect(&with_database(base_url, "postgres"))
                    .await
                    .expect("connects to the maintenance database");
                // oxsum change (not upstream): SQLx 0.9 requires explicit trust for generated scratch DDL.
                sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
                    .execute(&admin)
                    .await
                    .expect("creates a database");
                let url = with_database(base_url, &name);
                Self::connect(url, name.clone(), Some((admin, name))).await
            }
        }
    }

    async fn connect(
        url: String,
        database: String,
        cleanup: Option<(sqlx::PgPool, String)>,
    ) -> Self {
        let ledger = LedgerId::new(format!("pg-{database}")).expect("valid");
        // oxsum change (not upstream): the store's pool asks for five backends,
        // not sqlx's default ten. Every nextest process holds one of these, and
        // a shared `DATABASE_URL` cluster also serves the rest of the workspace
        // suite — the default budget oversubscribes `max_connections` until
        // `CREATE DATABASE` answers PoolTimedOut instead.
        let options = url
            .parse::<sqlx::postgres::PgConnectOptions>()
            .expect("a postgres url")
            // The ledger's tables land in their own schema instead of
            // competing with `public` for names, as `connect_with` does.
            .options([("search_path", "doubleentry")]);
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .expect("connects");
        let store = PostgresStore::<2>::new(pool, ledger);
        store.migrate().await.expect("schema applies");
        let url_for_reopen = url.clone();

        let mut accounts = AccountRegistry::new();
        let left = accounts
            .register_path("Pg:Left", date!(2000 - 01 - 01))
            .expect("registers");
        let right = accounts
            .register_path("Pg:Right", date!(2000 - 01 - 01))
            .expect("registers");
        // Persist the handle bindings, not just the paths: a handle is a
        // position, and re-deriving positions on restart would repoint history.
        for record in accounts.records() {
            store.register_account(&record).await.expect("registers");
        }

        Self {
            _owned_container: None,
            url: url_for_reopen,
            cleanup,
            store,
            accounts,
            calendar: PeriodCalendar::new(),
            policy: LedgerPolicy::default(),
            left,
            right,
        }
    }

    fn ctx(&self) -> SealContext<'_> {
        SealContext {
            accounts: &self.accounts,
            calendar: &self.calendar,
            policy: &self.policy,
        }
    }

    fn entry(&self, key: &[u8], minor: i64) -> Entry<Balanced, 2> {
        self.entry_on(key, minor, date!(2026 - 03 - 15))
    }

    fn entry_on(&self, key: &[u8], minor: i64, on: time::Date) -> Entry<Balanced, 2> {
        Entry::<Draft, 2>::new(
            EntryId::generate(),
            IdempotencyKey::new(key.to_vec()).expect("valid"),
            on,
        )
        .debit(self.left, Eur::from_minor(minor), Currency::EUR)
        .credit(self.right, Eur::from_minor(minor), Currency::EUR)
        .seal(&self.ctx())
        .expect("balances")
    }

    fn key(&self) -> BalanceKey {
        BalanceKey {
            account: self.left,
            currency: Currency::EUR,
            layer: Layer::Settled,
        }
    }
}

/// The suite that decides whether an implementation is a backend.
#[tokio::test]
async fn the_postgres_backend_conforms() {
    let h = Harness::start().await;
    let report = doubleentry::storage::conformance::check_all(&h.store).await;
    report.assert_passed();
}

/// The same suite, with positions assigned out of band instead of inline.
#[tokio::test]
async fn the_deferred_backend_conforms() {
    let h = Harness::start_isolated().await;
    let deferred = PostgresStore::<2>::with_sequencing(
        h.store.pool().clone(),
        h.store.ledger().clone(),
        Sequencing::Deferred,
    );
    let report = doubleentry::storage::conformance::check_all(&deferred).await;
    report.assert_passed();
}

#[tokio::test]
async fn deferred_appends_are_durable_before_they_are_sequenced() {
    // The window the mode exists to create: recorded and safe from loss, but not
    // yet placed in the log and so not yet provable.
    let h = Harness::start_isolated().await;
    let store = PostgresStore::<2>::with_sequencing(
        h.store.pool().clone(),
        h.store.ledger().clone(),
        Sequencing::Deferred,
    );

    let entry = h.entry(b"deferred", 1000);
    let id = entry.id();
    let recorded = store
        .append(&EntryBatch::single(entry))
        .await
        .expect("appends");

    assert_eq!(recorded[0].index, None, "no position before sequencing");
    assert!(recorded[0].require_index().is_err());

    // Durable and findable …
    let found = store.get(id).await.expect("reads").expect("present");
    assert_eq!(found.index, None);
    // … but not in the log.
    assert_eq!(store.len().await.expect("reads"), 0);
    assert_eq!(store.head().await.expect("reads").size, 0);

    // The watermark is cluster-wide, so a pass may decline until unrelated
    // transactions elsewhere in the instance have finished.
    let mut placed = 0;
    for _ in 0..64 {
        placed += store.sequence().await.expect("sequences");
        if placed > 0 {
            break;
        }
    }
    assert_eq!(placed, 1);

    let placed = store.get(id).await.expect("reads").expect("present");
    assert_eq!(placed.require_index().expect("sequenced").get(), 0);
    assert_eq!(store.len().await.expect("reads"), 1);

    // And now provable.
    let head = store.head().await.expect("reads");
    let proof = store
        .prove_inclusion(placed.index.expect("sequenced"))
        .await
        .expect("proves");
    assert!(proof.verify(&placed.content_hash, &head));

    // A second pass has nothing left to do.
    assert_eq!(store.sequence().await.expect("sequences"), 0);
}

#[tokio::test]
async fn deferred_sequencing_loses_nothing_under_concurrency() {
    // The reason the sequencer advances on a commit-order watermark rather than
    // a high-water mark: with concurrent writers, rows commit out of order, and
    // a reader tracking "the highest thing I have seen" steps over the ones that
    // commit late and never picks them up again.
    let h = Harness::start_isolated().await;
    let store = PostgresStore::<2>::with_sequencing(
        h.store.pool().clone(),
        h.store.ledger().clone(),
        Sequencing::Deferred,
    );

    // Writers and sequencer run at the same time, so passes see partial state.
    let mut writers = Vec::new();
    for i in 0..48i64 {
        let store = store.clone();
        let entry = h.entry(format!("race-{i}").as_bytes(), 100 + i);
        writers.push(tokio::spawn(async move {
            store.append(&EntryBatch::single(entry)).await
        }));
    }
    let sequencer = {
        let store = store.clone();
        tokio::spawn(async move {
            let mut total = 0u64;
            for _ in 0..24 {
                total += store.sequence().await.expect("sequences");
                tokio::task::yield_now().await;
            }
            total
        })
    };

    for writer in writers {
        writer.await.expect("task completes").expect("appends");
    }
    sequencer.await.expect("task completes");

    // Drain whatever the interleaving left unplaced. Bounded, because the
    // cluster-wide watermark means a pass can legitimately place nothing.
    for _ in 0..256 {
        store.sequence().await.expect("sequences");
        if store.len().await.expect("reads") == 48 {
            break;
        }
    }

    assert_eq!(
        store.len().await.expect("reads"),
        48,
        "every recorded entry must end up in the log"
    );

    // Positions are dense and gap-free, with nothing skipped.
    let mut seen = Vec::new();
    let mut cursor = Some(Cursor::start().with_limit(10));
    while let Some(c) = cursor {
        let page = store.page(c).await.expect("pages");
        seen.extend(
            page.records
                .iter()
                .map(|r| r.require_index().expect("sequenced").get()),
        );
        cursor = page.next;
    }
    assert_eq!(seen, (0..48).collect::<Vec<_>>());

    // And the log the sequencer built is the log the definition describes.
    let head = store.head().await.expect("reads");
    let mut leaves = Vec::new();
    let mut cursor = Some(Cursor::start().with_limit(100));
    while let Some(c) = cursor {
        let page = store.page(c).await.expect("pages");
        leaves.extend(page.records.iter().map(|r| r.content_hash));
        cursor = page.next;
    }
    assert_eq!(head, doubleentry::MerkleLog::from_leaves(leaves).head());
}

#[tokio::test]
async fn concurrent_sequencing_passes_do_not_duplicate_positions() {
    let h = Harness::start_isolated().await;
    let store = PostgresStore::<2>::with_sequencing(
        h.store.pool().clone(),
        h.store.ledger().clone(),
        Sequencing::Deferred,
    );

    for i in 0..20i64 {
        store
            .append(&EntryBatch::single(
                h.entry(format!("dup-{i}").as_bytes(), 100 + i),
            ))
            .await
            .expect("appends");
    }

    // Several sequencers at once; the advisory lock must make all but one wait.
    let mut passes = Vec::new();
    for _ in 0..6 {
        let store = store.clone();
        passes.push(tokio::spawn(async move { store.sequence().await }));
    }
    let mut total = 0u64;
    for pass in passes {
        total += pass.await.expect("task completes").expect("sequences");
    }
    for _ in 0..64 {
        if store.len().await.expect("reads") == 20 {
            break;
        }
        total += store.sequence().await.expect("sequences");
    }

    assert_eq!(total, 20, "each entry must be sequenced exactly once");
    assert_eq!(store.len().await.expect("reads"), 20);
}

#[tokio::test]
async fn migration_is_idempotent() {
    // A backend is restarted far more often than it is created, so applying the
    // schema again must be a no-op rather than a startup failure.
    let h = Harness::start().await;
    h.store.migrate().await.expect("second run succeeds");
    h.store.migrate().await.expect("third run succeeds");

    // And the schema still works afterwards.
    h.store
        .append(&EntryBatch::single(h.entry(b"after-migrate", 100)))
        .await
        .expect("appends");
    assert_eq!(h.store.len().await.expect("reads"), 1);
}

/// oxsum change (not upstream): a restart records and compares the complete
/// canonical revision; missing old metadata and a stale revision still upgrade.
#[tokio::test]
async fn migration_revision_skips_current_ddl_and_upgrades_missing_or_stale_metadata() {
    let h = Harness::start().await;
    let revision: String =
        sqlx::query_scalar("SELECT schema_revision FROM ledger_meta WHERE only_row = 1")
            .fetch_one(h.store.pool())
            .await
            .expect("a successful first migration records its revision");
    assert_eq!(revision.len(), 64);
    let trigger_before: i64 = sqlx::query_scalar(
        "SELECT oid::bigint FROM pg_trigger WHERE tgrelid = 'postings'::regclass \
         AND tgname = 'postings_balanced'",
    )
    .fetch_one(h.store.pool())
    .await
    .expect("the balance trigger exists");
    h.store.migrate().await.expect("current reopens");
    let trigger_after: i64 = sqlx::query_scalar(
        "SELECT oid::bigint FROM pg_trigger WHERE tgrelid = 'postings'::regclass \
         AND tgname = 'postings_balanced'",
    )
    .fetch_one(h.store.pool())
    .await
    .expect("the same trigger remains");
    assert_eq!(
        trigger_before, trigger_after,
        "a current reopen must not replace DDL"
    );

    sqlx::query("ALTER TABLE ledger_meta DROP COLUMN schema_revision")
        .execute(h.store.pool())
        .await
        .expect("simulates an older ledger");
    h.store
        .migrate()
        .await
        .expect("pre-revision metadata upgrades");
    let upgraded: String =
        sqlx::query_scalar("SELECT schema_revision FROM ledger_meta WHERE only_row = 1")
            .fetch_one(h.store.pool())
            .await
            .expect("upgraded revision reads");
    assert_eq!(upgraded, revision);

    sqlx::query("UPDATE ledger_meta SET schema_revision = 'older-canonical-schema'")
        .execute(h.store.pool())
        .await
        .expect("simulates a previous revision");
    sqlx::query("DROP TRIGGER postings_balanced ON postings")
        .execute(h.store.pool())
        .await
        .expect("simulates its older DDL");
    h.store
        .migrate()
        .await
        .expect("the changed revision reapplies DDL");
    let upgraded: String =
        sqlx::query_scalar("SELECT schema_revision FROM ledger_meta WHERE only_row = 1")
            .fetch_one(h.store.pool())
            .await
            .expect("changed revision reads");
    assert_eq!(upgraded, revision);
    let restored: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid = 'postings'::regclass \
         AND tgname = 'postings_balanced')",
    )
    .fetch_one(h.store.pool())
    .await
    .expect("trigger reads");
    assert!(restored);
    h.store
        .append(&EntryBatch::single(h.entry(b"after-revision-upgrade", 100)))
        .await
        .expect("the upgraded ledger appends");
    assert_eq!(h.store.len().await.expect("reads"), 1);
}

/// oxsum change (not upstream): even failure at the final stamp cannot commit
/// replacement triggers or mark an incomplete migration as current.
#[tokio::test]
async fn failed_migration_rolls_back_ddl_and_revision_together() {
    let h = Harness::start().await;
    sqlx::query("UPDATE ledger_meta SET schema_revision = 'previous-revision'")
        .execute(h.store.pool())
        .await
        .expect("sets the old revision");
    sqlx::query("DROP TRIGGER postings_balanced ON postings")
        .execute(h.store.pool())
        .await
        .expect("simulates older DDL");
    sqlx::Executor::execute(
        h.store.pool(),
        "CREATE FUNCTION refuse_revision_stamp() RETURNS trigger AS $$ \
         BEGIN RAISE EXCEPTION 'injected revision stamp failure'; END; $$ LANGUAGE plpgsql; \
         CREATE TRIGGER refuse_revision_stamp BEFORE INSERT OR UPDATE ON ledger_meta \
         FOR EACH ROW EXECUTE FUNCTION refuse_revision_stamp();",
    )
    .await
    .expect("installs the final-write fault");
    let error = h.store.migrate().await.expect_err("the final stamp fails");
    assert!(
        error
            .to_string()
            .contains("injected revision stamp failure"),
        "{error}"
    );
    let revision: String =
        sqlx::query_scalar("SELECT schema_revision FROM ledger_meta WHERE only_row = 1")
            .fetch_one(h.store.pool())
            .await
            .expect("old revision reads");
    assert_eq!(revision, "previous-revision");
    let replaced: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid = 'postings'::regclass \
         AND tgname = 'postings_balanced')",
    )
    .fetch_one(h.store.pool())
    .await
    .expect("rolled-back DDL reads");
    assert!(
        !replaced,
        "the replacement trigger must roll back with the stamp"
    );
    sqlx::query("DROP TRIGGER refuse_revision_stamp ON ledger_meta")
        .execute(h.store.pool())
        .await
        .expect("removes the fault");
    h.store
        .migrate()
        .await
        .expect("a failed revision remains retryable");
    h.store
        .append(&EntryBatch::single(h.entry(b"after-migration-retry", 100)))
        .await
        .expect("the retry leaves a working ledger");
}

/// oxsum change (not upstream): a matching revision never bypasses ownership,
/// and a stale foreign ledger is refused before its DDL can be changed.
#[tokio::test]
async fn migration_revision_never_bypasses_ledger_ownership() {
    let h = Harness::start().await;
    let other = PostgresStore::<2>::new(h.store.pool().clone(), LedgerId::new("other").unwrap());
    for stale in [false, true] {
        if stale {
            sqlx::query("UPDATE ledger_meta SET schema_revision = 'foreign-previous-revision'")
                .execute(h.store.pool())
                .await
                .expect("simulates an older foreign ledger");
        }
        let before: String =
            sqlx::query_scalar("SELECT schema_revision FROM ledger_meta WHERE only_row = 1")
                .fetch_one(h.store.pool())
                .await
                .expect("revision reads");
        assert!(matches!(
            other.migrate().await,
            Err(PostgresError::WrongLedger { .. })
        ));
        let after: String =
            sqlx::query_scalar("SELECT schema_revision FROM ledger_meta WHERE only_row = 1")
                .fetch_one(h.store.pool())
                .await
                .expect("revision still reads");
        assert_eq!(after, before);
    }
}

/// oxsum change (not upstream): cancelling a blocked upgrade must not retain
/// the old session-scoped migration lock or publish an incomplete revision.
#[tokio::test]
async fn cancelled_migration_releases_ownership_and_retries_the_old_revision() {
    let h = Harness::start().await;
    sqlx::query("UPDATE ledger_meta SET schema_revision = 'cancelled-previous-revision'")
        .execute(h.store.pool())
        .await
        .expect("sets the previous revision");
    let mut reader = h.store.pool().begin().await.expect("begins a held reader");
    sqlx::query("SELECT entry_id FROM postings LIMIT 0")
        .execute(&mut *reader)
        .await
        .expect("holds the postings relation");
    let reader_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *reader)
        .await
        .expect("identifies the blocker");
    let migration_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(
            h.url
                .parse::<sqlx::postgres::PgConnectOptions>()
                .expect("a valid URL")
                .application_name("cancelled-ledger-migration"),
        )
        .await
        .expect("opens the independent migration pool");
    let store = PostgresStore::<2>::new(migration_pool.clone(), h.store.ledger().clone());
    let migration = tokio::spawn(async move { store.migrate().await });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname = current_database() \
                 AND application_name = 'cancelled-ledger-migration' \
                 AND $1 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(reader_pid)
            .fetch_one(h.store.pool())
            .await
            .expect("observes the lock wait");
            if blocked {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the stale revision reaches actual DDL and waits for the reader");
    migration.abort();
    assert!(
        migration
            .await
            .expect_err("the upgrade task is cancelled")
            .is_cancelled()
    );
    reader
        .rollback()
        .await
        .expect("releases the relation blocker");
    // Reuse the live pool after ordinary SQLx cleanup. Closing the pool here
    // would also release a leaked session lock and conceal the old failure.
    let mut reused =
        tokio::time::timeout(std::time::Duration::from_secs(5), migration_pool.acquire())
            .await
            .expect("the cancelled connection returns to its pool")
            .expect("the pool remains usable");
    sqlx::query("SELECT 1")
        .execute(&mut *reused)
        .await
        .expect("queued rollback has flushed");
    drop(reused);
    let mut observer = h
        .store
        .pool()
        .begin()
        .await
        .expect("opens an independent observer");
    let released: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(0x6f78_7375_6d6d_6967i64)
        .fetch_one(&mut *observer)
        .await
        .expect("observes migration ownership");
    assert!(
        released,
        "the live pool must not retain migration ownership"
    );
    observer.rollback().await.expect("releases the probe");
    let revision: String = sqlx::query_scalar("SELECT schema_revision FROM ledger_meta")
        .fetch_one(h.store.pool())
        .await
        .expect("the interrupted revision reads");
    assert_eq!(revision, "cancelled-previous-revision");
    tokio::time::timeout(std::time::Duration::from_secs(5), h.store.migrate())
        .await
        .expect("the migration lock is no longer retained")
        .expect("the previous revision retries");
    h.store
        .append(&EntryBatch::single(
            h.entry(b"after-cancelled-migration", 100),
        ))
        .await
        .expect("the retried ledger works");
    migration_pool.close().await;
}

#[tokio::test]
async fn entries_round_trip_through_the_database() {
    let h = Harness::start().await;
    let original = h.entry(b"round-trip", 119_000);
    let id = original.id();
    let hash = original.content_hash();

    h.store
        .append(&EntryBatch::single(original.clone()))
        .await
        .expect("appends");

    let loaded = h.store.get(id).await.expect("reads").expect("present");
    assert_eq!(loaded.content_hash, hash);
    assert_eq!(loaded.entry.postings().len(), 2);
    assert_eq!(loaded.entry.booking_date(), original.booking_date());
    // Byte-for-byte: the hash is recomputed on load and compared.
    assert_eq!(loaded.entry.content_hash(), hash);
}

#[tokio::test]
async fn a_tampered_row_is_caught_on_read() {
    let h = Harness::start().await;
    let entry = h.entry(b"tamper", 1000);
    let id = entry.id();
    h.store
        .append(&EntryBatch::single(entry))
        .await
        .expect("appends");

    // Reach past the engine and alter a posting, as a compromised operator or a
    // corrupt page would.
    sqlx::query("UPDATE postings SET amount_minor = amount_minor + 1 WHERE posting_index = 0")
        .execute(h.store.pool())
        .await
        .expect("updates");

    match h.store.get(id).await {
        Err(PostgresError::Integrity(e)) => {
            assert_ne!(e.actual, e.expected, "the mismatch must be reported");
        }
        other => panic!("expected an integrity failure, got {other:?}"),
    }
}

#[tokio::test]
async fn concurrent_appends_produce_dense_ordered_indices() {
    // The reason `log_index` is not a SEQUENCE: values consumed before commit
    // can commit out of order, leaving a gap a reader steps over permanently.
    let h = Harness::start().await;

    let mut tasks = Vec::new();
    for i in 0..24i64 {
        let store = h.store.clone();
        let entry = h.entry(format!("concurrent-{i}").as_bytes(), 100 + i);
        tasks.push(tokio::spawn(async move {
            store
                .append(&EntryBatch::single(entry))
                .await
                .expect("appends")
        }));
    }
    for task in tasks {
        task.await.expect("task completes");
    }

    assert_eq!(h.store.len().await.expect("reads"), 24);

    let mut seen = Vec::new();
    let mut cursor = Some(Cursor::start().with_limit(5));
    while let Some(c) = cursor {
        let page = h.store.page(c).await.expect("pages");
        seen.extend(
            page.records
                .iter()
                .map(|r| r.require_index().expect("sequenced").get()),
        );
        cursor = page.next;
    }
    assert_eq!(
        seen,
        (0..24).collect::<Vec<_>>(),
        "indices must be dense and gap-free under concurrency"
    );
}

#[tokio::test]
async fn concurrent_replays_of_one_key_append_once() {
    // At-least-once delivery means the same transaction arrives twice at once.
    let h = Harness::start().await;

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let store = h.store.clone();
        let entry = h.entry(b"same-key", 4242);
        tasks.push(tokio::spawn(async move {
            store.append(&EntryBatch::single(entry)).await
        }));
    }

    let mut new_count = 0;
    for task in tasks {
        let outcome = task.await.expect("task completes").expect("appends");
        if outcome[0].is_new {
            new_count += 1;
        }
    }

    assert_eq!(new_count, 1, "exactly one racer may win");
    assert_eq!(h.store.len().await.expect("reads"), 1);
}

#[tokio::test]
async fn concurrent_draws_cannot_together_breach_a_balance_limit() {
    // The failure a balance limit exists to prevent, and the one a naive
    // implementation still allows: two withdrawals that each fit the balance
    // read separately, and together do not. Checking before the write reads a
    // pre-image both racers see; the row lock inside the write is what makes
    // the invariant hold rather than usually hold.
    let h = Harness::start().await;

    let mut limited = h.accounts.clone();
    limited
        .set_limit(h.left, doubleentry::account::BalanceLimit::NoCreditBalance)
        .expect("registered");
    for record in limited.records() {
        h.store
            .register_account(&record)
            .await
            .expect("master data updates");
    }

    // Fund it with exactly 10.00 …
    h.store
        .append(&EntryBatch::single(h.entry(b"limit-funding", 1_000)))
        .await
        .expect("appends");

    // … then race eight withdrawals of 4.00. At most two can be accepted.
    let draw = |key: &[u8]| {
        Entry::<Draft, 2>::new(
            EntryId::generate(),
            IdempotencyKey::new(key.to_vec()).expect("valid"),
            date!(2026 - 03 - 16),
        )
        .credit(h.left, Eur::from_minor(400), Currency::EUR)
        .debit(h.right, Eur::from_minor(400), Currency::EUR)
        .seal(&SealContext {
            accounts: &limited,
            calendar: &h.calendar,
            policy: &h.policy,
        })
        .expect("balances")
    };

    let mut tasks = Vec::new();
    for i in 0..8u8 {
        let store = h.store.clone();
        let entry = draw(format!("draw-{i}").as_bytes());
        tasks.push(tokio::spawn(async move {
            store.append(&EntryBatch::single(entry)).await
        }));
    }

    let mut accepted = 0;
    for task in tasks {
        match task.await.expect("task completes") {
            Ok(_) => accepted += 1,
            Err(PostgresError::LimitBreached { .. }) => {}
            Err(e) => panic!("unexpected failure: {e}"),
        }
    }

    assert_eq!(accepted, 2, "10.00 funds exactly two withdrawals of 4.00");
    let net = h
        .store
        .balance(h.key(), BalanceQuery::all())
        .await
        .expect("reads")
        .signed_net()
        .expect("no overflow");
    assert_eq!(net, Eur::from_minor(200));
    assert!(!net.is_negative(), "the limit must hold under concurrency");
}

#[tokio::test]
async fn a_conflicting_key_is_refused_without_writing() {
    let h = Harness::start().await;
    h.store
        .append(&EntryBatch::single(h.entry(b"key", 100)))
        .await
        .expect("appends");

    let err = h
        .store
        .append(&EntryBatch::single(h.entry(b"key", 999)))
        .await
        .expect_err("must be refused");
    assert!(matches!(err, PostgresError::IdempotencyConflict { .. }));
    assert_eq!(h.store.len().await.expect("reads"), 1);
}

#[tokio::test]
async fn a_batch_rolls_back_as_a_whole() {
    let h = Harness::start().await;
    h.store
        .append(&EntryBatch::single(h.entry(b"existing", 100)))
        .await
        .expect("appends");

    let good = h.entry(b"batch-good", 500);
    let good_id = good.id();
    let poison = h.entry(b"existing", 999); // same key, different content
    let batch = EntryBatch::new(vec![good, poison]).expect("non-empty");

    assert!(h.store.append(&batch).await.is_err());
    assert_eq!(h.store.len().await.expect("reads"), 1);
    assert!(
        h.store.get(good_id).await.expect("reads").is_none(),
        "the valid half of a refused batch must not survive"
    );
}

/// The borrowed-transaction append (oxsum, D05): the caller's transaction
/// carries both the ledger write and a caller-schema row, and both commit or
/// roll back as one.
#[tokio::test]
async fn append_in_tx_commits_the_entry_and_the_caller_row_together() {
    let h = Harness::start().await;

    let mut tx = h.store.pool().begin().await.expect("begins");
    // The caller's own write, schema-qualified — an operation row in oxsum, a
    // scratch table here.
    sqlx::query("CREATE TEMPORARY TABLE caller_effects (mark text NOT NULL)")
        .execute(&mut *tx)
        .await
        .expect("creates the caller table");
    sqlx::query("INSERT INTO caller_effects (mark) VALUES ('settled')")
        .execute(&mut *tx)
        .await
        .expect("writes the caller row");

    let recorded = h
        .store
        .append_in_tx(&mut tx, &EntryBatch::single(h.entry(b"shared-tx", 100)))
        .await
        .expect("appends inside the caller's transaction");
    assert!(recorded.first().expect("one record").is_new);

    // The caller's own statements still resolve — its qualified and temp names
    // are unaffected by the transaction's search_path now pinning the ledger.
    sqlx::query("INSERT INTO caller_effects (mark) VALUES ('after-append')")
        .execute(&mut *tx)
        .await
        .expect("the caller's schema still resolves after the append");

    tx.commit().await.expect("commits");

    assert_eq!(h.store.len().await.expect("reads"), 1);
}

/// A rollback after the borrowed append leaves nothing behind: no entry, no
/// node, no caller row — the failure-injection half of A12.
#[tokio::test]
async fn append_in_tx_rolled_back_leaves_no_entry_no_node_no_row() {
    let h = Harness::start().await;

    let mut tx = h.store.pool().begin().await.expect("begins");
    sqlx::query("CREATE TEMPORARY TABLE caller_effects (mark text NOT NULL)")
        .execute(&mut *tx)
        .await
        .expect("creates the caller table");
    h.store
        .append_in_tx(&mut tx, &EntryBatch::single(h.entry(b"rolled-back", 100)))
        .await
        .expect("the append itself succeeds");
    // Enough entries that at least one MMR node would have been written inside
    // the transaction — the fault must take the tree's writes with it too.
    h.store
        .append_in_tx(&mut tx, &EntryBatch::single(h.entry(b"rolled-back-2", 200)))
        .await
        .expect("the second append also succeeds");
    // The injected fault: the caller's own write fails mid-transaction
    // (a division by zero), so the whole unit — entry, nodes, caller rows —
    // aborts.
    sqlx::query("INSERT INTO caller_effects (mark) VALUES ('boom' || (1/0)::text)")
        .execute(&mut *tx)
        .await
        .ok();
    tx.rollback().await.expect("rolls back");

    assert_eq!(
        h.store.len().await.expect("reads"),
        0,
        "a rolled-back borrowed append leaves no entry"
    );
    assert!(
        h.store
            .get_by_key(&doubleentry::IdempotencyKey::new(b"rolled-back".to_vec()).unwrap())
            .await
            .expect("reads")
            .is_none(),
        "a rolled-back borrowed append leaves no idempotency claim"
    );
    // The MMR nodes went with it: the next honest append starts the tree at
    // size 0 rather than skipping rolled-back node positions.
    let head = h.store.head().await.expect("reads");
    assert_eq!(
        head.size, 0,
        "a rolled-back borrowed append leaves no nodes"
    );
}

/// Two borrowed appends racing one ledger still serialise on the append lock:
/// the loser's transaction waits, then appends the next dense index.
#[tokio::test]
async fn append_in_tx_serialises_with_the_append_lock() {
    let h = Harness::start().await;

    let mut slow = h.store.pool().begin().await.expect("begins");
    h.store
        .append_in_tx(&mut slow, &EntryBatch::single(h.entry(b"first", 100)))
        .await
        .expect("appends");

    // The second writer blocks inside append_in_tx until the first commits —
    // the advisory lock is the transaction's, held to its end.
    let store = h.store.clone();
    let second = h.entry(b"second", 200);
    let blocked = tokio::spawn(async move {
        let mut tx = store.pool().begin().await.expect("begins");
        store
            .append_in_tx(&mut tx, &EntryBatch::single(second))
            .await
            .expect("appends once the lock frees");
        tx.commit().await.expect("commits");
    });

    // Give the blocked writer a moment to actually wait on the lock, then let
    // the first through.
    tokio::task::yield_now().await;
    slow.commit().await.expect("commits");
    blocked.await.expect("the racing task finishes");

    let mut indices = Vec::new();
    let mut cursor = Some(Cursor::start());
    while let Some(c) = cursor {
        let page = h.store.page(c).await.expect("pages");
        indices.extend(
            page.records
                .iter()
                .map(|r| r.require_index().expect("sequenced").get()),
        );
        cursor = page.next;
    }
    assert_eq!(
        indices,
        vec![0, 1],
        "borrowed appends keep the log dense and ordered"
    );
}

/// The wrapper keeps its contract while the borrowed path exists: a plain
/// `append` interleaved with a committed borrowed append still reads the
/// accumulator right — no position skipped, no node lost.
#[tokio::test]
async fn append_and_append_in_tx_share_one_log() {
    let h = Harness::start().await;

    h.store
        .append(&EntryBatch::single(h.entry(b"wrapper", 100)))
        .await
        .expect("the wrapper appends");

    let mut tx = h.store.pool().begin().await.expect("begins");
    h.store
        .append_in_tx(&mut tx, &EntryBatch::single(h.entry(b"borrowed", 200)))
        .await
        .expect("the borrowed append follows it");
    tx.commit().await.expect("commits");

    let page = h
        .store
        .page(Cursor::start().with_limit(10))
        .await
        .expect("pages");
    let indices: Vec<u64> = page
        .records
        .iter()
        .map(|r| r.require_index().expect("sequenced").get())
        .collect();
    assert_eq!(indices, vec![0, 1]);

    // Both entries prove against the same tree — the borrowed append's nodes
    // committed to the same MMR the wrapper's did.
    let head = h.store.head().await.expect("reads");
    for record in &page.records {
        let proof = h
            .store
            .prove_inclusion(record.require_index().expect("sequenced"))
            .await
            .expect("proves");
        assert!(
            proof.verify(&record.content_hash, &head),
            "an entry written through a borrowed transaction must still prove"
        );
    }
}

#[tokio::test]
async fn the_database_refuses_an_unbalanced_entry_directly() {
    // Defence in depth: the engine cannot produce one, but the deferred trigger
    // is what protects the table from everything that is not the engine.
    let h = Harness::start().await;
    let mut tx = h.store.pool().begin().await.expect("begins");

    let entry_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO entries (log_index, entry_id, idempotency_key, content_hash, \
         booking_date, value_date) \
         VALUES (0, $1, $2, $3, DATE '2026-03-15', DATE '2026-03-15')",
    )
    .bind(entry_id)
    .bind(vec![1u8])
    .bind(vec![0u8; 32])
    .execute(&mut *tx)
    .await
    .expect("inserts the entry");

    for (index, direction, amount) in [(0i16, "D", 100i64), (1, "C", 90)] {
        sqlx::query(
            "INSERT INTO postings (entry_id, posting_index, account_index, direction, \
             amount_minor, currency, layer) VALUES ($1, $2, $3, $4, $5, 'EUR', 'settled')",
        )
        .bind(entry_id)
        .bind(index)
        .bind(0i32)
        .bind(direction)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .expect("inserts the posting");
    }

    assert!(
        tx.commit().await.is_err(),
        "the deferred trigger must reject an unbalanced entry at COMMIT"
    );
}

/// A pending side offset by a settled one nets to zero per currency, and leaves
/// both layers permanently out of balance. The trigger keys on the layer for
/// exactly this shape.
#[tokio::test]
async fn the_database_refuses_an_entry_that_nets_across_layers() {
    let h = Harness::start().await;
    let mut tx = h.store.pool().begin().await.expect("begins");

    let entry_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO entries (log_index, entry_id, idempotency_key, content_hash, \
         booking_date, value_date) \
         VALUES (0, $1, $2, $3, DATE '2026-03-15', DATE '2026-03-15')",
    )
    .bind(entry_id)
    .bind(vec![2u8])
    .bind(vec![0u8; 32])
    .execute(&mut *tx)
    .await
    .expect("inserts the entry");

    for (index, direction, layer) in [(0i16, "D", "pending"), (1, "C", "settled")] {
        sqlx::query(
            "INSERT INTO postings (entry_id, posting_index, account_index, direction, \
             amount_minor, currency, layer) VALUES ($1, $2, $3, $4, 100, 'EUR', $5)",
        )
        .bind(entry_id)
        .bind(index)
        .bind(0i32)
        .bind(direction)
        .bind(layer)
        .execute(&mut *tx)
        .await
        .expect("inserts the posting");
    }

    assert!(
        tx.commit().await.is_err(),
        "the deferred trigger must reject an entry that only balances across layers"
    );
}

#[tokio::test]
async fn balances_and_trial_balances_agree_with_the_log() {
    let h = Harness::start().await;
    for i in 0..5i64 {
        h.store
            .append(&EntryBatch::single(
                h.entry(format!("bal-{i}").as_bytes(), 100),
            ))
            .await
            .expect("appends");
    }

    let balance = h
        .store
        .balance(h.key(), BalanceQuery::all())
        .await
        .expect("reads");
    assert_eq!(balance.debits, Eur::from_minor(500));
    assert_eq!(balance.credits, Eur::ZERO);

    // Gross totals survive netting.
    let tb = h
        .store
        .trial_balance(BalanceQuery::all())
        .await
        .expect("reads");
    let totals = tb
        .totals(Currency::EUR, Layer::Settled)
        .expect("no overflow");
    assert!(totals.is_balanced());
    assert_eq!(totals.debits, Eur::from_minor(500));

    // As-of reads reconstruct an earlier state.
    let earlier = h
        .store
        .balance(h.key(), BalanceQuery::over_prefix(2))
        .await
        .expect("reads");
    assert_eq!(earlier.debits, Eur::from_minor(200));
}

#[tokio::test]
async fn proofs_verify_against_the_stored_log() {
    let h = Harness::start().await;
    for i in 0..9i64 {
        h.store
            .append(&EntryBatch::single(
                h.entry(format!("proof-{i}").as_bytes(), 10 + i),
            ))
            .await
            .expect("appends");
    }

    let head = h.store.head().await.expect("reads");
    assert_eq!(head.size, 9);

    let page = h
        .store
        .page(Cursor::start().with_limit(100))
        .await
        .expect("pages");
    for record in &page.records {
        let proof = h
            .store
            .prove_inclusion(record.require_index().expect("sequenced"))
            .await
            .expect("proves");
        assert!(
            proof.verify(&record.content_hash, &head),
            "index {} must be provable",
            record.require_index().expect("sequenced")
        );
    }

    // Growth is provably append-only.
    h.store
        .append(&EntryBatch::single(h.entry(b"grown", 77)))
        .await
        .expect("appends");
    let grown = h.store.head().await.expect("reads");
    let proof = h.store.prove_consistency(head.size).await.expect("proves");
    assert!(proof.verify(&head, &grown));
}

#[tokio::test]
async fn sealing_a_period_excludes_later_entries() {
    let h = Harness::start().await;

    h.store
        .append(&EntryBatch::single(h.entry_on(
            b"march",
            100,
            date!(2026 - 03 - 15),
        )))
        .await
        .expect("appends");
    h.store
        .append(&EntryBatch::single(h.entry_on(
            b"april",
            900,
            date!(2026 - 04 - 10),
        )))
        .await
        .expect("appends");

    let march = PeriodId::new("2026-03").expect("valid");
    h.store
        .define_period(
            &Period::new(march.clone(), date!(2026 - 03 - 01), date!(2026 - 03 - 31))
                .expect("valid range"),
        )
        .await
        .expect("defines");
    h.store
        .transition_period(&march, PeriodState::Closing)
        .await
        .expect("closes");

    let seal = h.store.seal_period(&march).await.expect("seals");

    // Seal a second period so the chain has an order to get wrong.
    let april = PeriodId::new("2026-04").expect("valid");
    h.store
        .define_period(
            &Period::new(april.clone(), date!(2026 - 04 - 01), date!(2026 - 04 - 30))
                .expect("valid range"),
        )
        .await
        .expect("defines");
    h.store
        .transition_period(&april, PeriodState::Closing)
        .await
        .expect("closes");
    let second = h.store.seal_period(&april).await.expect("seals");
    assert_eq!(second.prev_seal, Some(seal.seal_hash));

    // Reading them back must reproduce the chain, and it must verify.
    let stored = h.store.seals().await.expect("reads");
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].seal_hash, seal.seal_hash);
    assert_eq!(stored[1].seal_hash, second.seal_hash);

    let chain = doubleentry::SealChain::from_seals(h.store.ledger().clone(), stored)
        .expect("chains in the order it was read");
    chain.verify().expect("the reloaded chain verifies");

    assert!(seal.is_self_consistent());
    assert_eq!(seal.entry_count, 1, "only March belongs to March");
    assert_eq!(seal.prev_seal, None);
}

#[tokio::test]
async fn open_items_track_partial_settlement() {
    let h = Harness::start().await;

    let invoice = h.entry(b"invoice", 1000);
    let invoice_id = invoice.id();
    h.store
        .append(&EntryBatch::single(invoice))
        .await
        .expect("appends");

    // A payment: credit the receivable.
    let payment = Entry::<Draft, 2>::new(
        EntryId::generate(),
        IdempotencyKey::new(b"payment".to_vec()).expect("valid"),
        date!(2026 - 03 - 20),
    )
    .credit(h.left, Eur::from_minor(400), Currency::EUR)
    .debit(h.right, Eur::from_minor(400), Currency::EUR)
    .seal(&h.ctx())
    .expect("balances");
    let payment_id = payment.id();
    h.store
        .append(&EntryBatch::single(payment))
        .await
        .expect("appends");

    assert_eq!(
        h.store
            .open_items(h.key(), PostingCursor::start())
            .await
            .expect("reads")
            .items
            .len(),
        2
    );

    let clearing_id = ClearingId::generate();
    h.store
        .clear(
            Clearing::new(clearing_id, h.key(), date!(2026 - 03 - 20))
                .apply(PostingRef::new(invoice_id, 0), Eur::from_minor(400))
                .apply(PostingRef::new(payment_id, 0), Eur::from_minor(400)),
        )
        .await
        .expect("clears");

    let open = h
        .store
        .open_items(h.key(), PostingCursor::start())
        .await
        .expect("reads");
    assert_eq!(open.items.len(), 1, "the payment is fully applied");
    assert_eq!(open.items[0].posting, PostingRef::new(invoice_id, 0));
    assert_eq!(open.items[0].residual, Eur::from_minor(600));

    // Clearing is an assignment, never a movement.
    let balance = h
        .store
        .balance(h.key(), BalanceQuery::all())
        .await
        .expect("reads");
    assert_eq!(balance.debits, Eur::from_minor(1000));
    assert_eq!(balance.credits, Eur::from_minor(400));

    // Releasing it reopens both items.
    h.store
        .reset_clearing(clearing_id, date!(2026 - 04 - 01))
        .await
        .expect("resets");
    assert_eq!(
        h.store
            .open_items(h.key(), PostingCursor::start())
            .await
            .expect("reads")
            .items
            .len(),
        2
    );
}

#[tokio::test]
async fn over_applying_a_clearing_is_refused() {
    let h = Harness::start().await;
    let invoice = h.entry(b"invoice", 500);
    let invoice_id = invoice.id();
    h.store
        .append(&EntryBatch::single(invoice))
        .await
        .expect("appends");

    let payment = Entry::<Draft, 2>::new(
        EntryId::generate(),
        IdempotencyKey::new(b"payment".to_vec()).expect("valid"),
        date!(2026 - 03 - 20),
    )
    .credit(h.left, Eur::from_minor(900), Currency::EUR)
    .debit(h.right, Eur::from_minor(900), Currency::EUR)
    .seal(&h.ctx())
    .expect("balances");
    let payment_id = payment.id();
    h.store
        .append(&EntryBatch::single(payment))
        .await
        .expect("appends");

    let err = h
        .store
        .clear(
            Clearing::new(ClearingId::generate(), h.key(), date!(2026 - 03 - 20))
                .apply(PostingRef::new(invoice_id, 0), Eur::from_minor(900))
                .apply(PostingRef::new(payment_id, 0), Eur::from_minor(900)),
        )
        .await
        .expect_err("the invoice only has 500 open");
    assert!(matches!(err, PostgresError::Clearing(_)));

    // Nothing was written.
    assert_eq!(
        h.store
            .open_items(h.key(), PostingCursor::start())
            .await
            .expect("reads")
            .items
            .len(),
        2
    );
}

#[tokio::test]
async fn the_stored_tree_head_matches_a_full_rebuild() {
    // `head()` reads one row instead of rebuilding the tree. That row is derived
    // state, so it has to be checked against the definition — at every size,
    // including the ragged ones between powers of two.
    let h = Harness::start().await;
    let mut leaves = Vec::new();

    for i in 0..33i64 {
        let entry = h.entry(format!("head-{i}").as_bytes(), 100 + i);
        leaves.push(entry.content_hash());
        h.store
            .append(&EntryBatch::single(entry))
            .await
            .expect("appends");

        let stored = h.store.head().await.expect("reads");
        let rebuilt = doubleentry::MerkleLog::from_leaves(leaves.clone()).head();
        assert_eq!(stored, rebuilt, "head diverged at size {}", i + 1);
    }
}

#[tokio::test]
async fn a_page_returns_complete_entries() {
    // Postings are fetched for the whole page in one query; a grouping mistake
    // would silently hand back entries with the wrong legs.
    let h = Harness::start().await;
    let mut expected = Vec::new();
    for i in 0..12i64 {
        let entry = h.entry(format!("page-{i}").as_bytes(), 100 + i);
        expected.push((entry.id(), entry.content_hash()));
        h.store
            .append(&EntryBatch::single(entry))
            .await
            .expect("appends");
    }

    let mut seen = Vec::new();
    let mut cursor = Some(Cursor::start().with_limit(5));
    while let Some(c) = cursor {
        let page = h.store.page(c).await.expect("pages");
        for record in &page.records {
            assert_eq!(
                record.entry.postings().len(),
                2,
                "both legs must be present"
            );
            assert_eq!(
                record.entry.content_hash(),
                record.content_hash,
                "each entry must hash to what was stored beside it"
            );
            seen.push((record.entry.id(), record.content_hash));
        }
        cursor = page.next;
    }
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn the_memory_and_postgres_backends_agree() {
    // Differential check: the same operations against both backends must give
    // the same log, the same head, and the same balances.
    let h = Harness::start().await;
    let memory = doubleentry::storage::MemoryStore::<2>::new(
        doubleentry::storage::conformance::test_ledger(),
    );

    for i in 0..7i64 {
        let entry = h.entry(format!("agree-{i}").as_bytes(), 100 + i);
        let batch = EntryBatch::single(entry);
        let pg = h.store.append(&batch).await.expect("appends");
        let mem = memory.append(&batch).await.expect("appends");
        assert_eq!(pg[0].index, mem[0].index);
        assert_eq!(pg[0].content_hash, mem[0].content_hash);
    }

    assert_eq!(
        h.store.head().await.expect("reads"),
        memory.head().await.expect("reads"),
        "both backends must commit to the same root"
    );
    assert_eq!(
        h.store
            .balance(h.key(), BalanceQuery::all())
            .await
            .expect("reads"),
        memory
            .balance(h.key(), BalanceQuery::all())
            .await
            .expect("reads"),
    );
    assert_eq!(
        h.store
            .trial_balance(BalanceQuery::all())
            .await
            .expect("reads"),
        memory
            .trial_balance(BalanceQuery::all())
            .await
            .expect("reads"),
    );
}

/// The ledger can share a database with an application that already has its own
/// `accounts` table.
///
/// This is the whole point of keeping the ledger's tables in their own schema:
/// `accounts` is a name most accounting applications have already spent, and a
/// ledger that squats on it in `public` cannot be adopted without a rename.
#[tokio::test]
async fn the_ledger_coexists_with_an_application_schema() {
    let h = Harness::start().await;

    // An application table with a colliding name and an incompatible shape.
    sqlx::query(
        "CREATE TABLE public.accounts (              customer_id TEXT PRIMARY KEY,              iban        TEXT NOT NULL,              balance_ct  BIGINT NOT NULL          )",
    )
    .execute(h.store.pool())
    .await
    .expect("application table is created");
    sqlx::query("INSERT INTO public.accounts VALUES ('C-1', 'DE00', 4200)")
        .execute(h.store.pool())
        .await
        .expect("application row is written");

    // The ledger keeps working, and its own accounts are untouched.
    h.store
        .append(&EntryBatch::single(h.entry(b"coexist", 1_00)))
        .await
        .expect("appends");
    let ledger_accounts = h.store.accounts().await.expect("reads");
    assert_eq!(ledger_accounts.len(), 2);
    assert!(
        ledger_accounts
            .iter()
            .all(|r| r.account.path.to_string().starts_with("Pg:"))
    );

    // Two tables, two schemas, one database.
    let names: Vec<(String, String)> =
        sqlx::query_as("SELECT table_schema, table_name FROM information_schema.tables                         WHERE table_name = 'accounts' ORDER BY table_schema")
            .fetch_all(h.store.pool())
            .await
            .expect("reads catalogue");
    assert_eq!(
        names,
        vec![
            (DEFAULT_SCHEMA.to_owned(), "accounts".to_owned()),
            ("public".to_owned(), "accounts".to_owned()),
        ]
    );

    // And the application's row is still its own.
    let balance: i64 =
        sqlx::query_scalar("SELECT balance_ct FROM public.accounts WHERE customer_id = 'C-1'")
            .fetch_one(h.store.pool())
            .await
            .expect("reads application row");
    assert_eq!(balance, 4200);
}

/// oxsum change (not upstream): a store pins its own schema per transaction, so a pool
/// whose connections resolve elsewhere is no longer a misconfiguration — the store's
/// schema wins, and nothing lands where the pool pointed.
#[tokio::test]
async fn the_store_pins_its_own_schema_over_the_pools() {
    let h = Harness::start().await;
    let url = h.url.clone();

    // A pool with no `search_path` of its own: unqualified names resolve to `public`,
    // which is exactly where a ledger must not put its tables.
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connects");
    let store = PostgresStore::<2>::new(pool, LedgerId::new("stray").expect("valid"))
        .in_schema("stray_ledger");

    store
        .migrate()
        .await
        .expect("the store's own schema is pinned");
    assert_eq!(store.schema(), "stray_ledger");

    let schemas: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT table_schema::text FROM information_schema.tables \
         WHERE table_name = 'entries' ORDER BY 1",
    )
    .fetch_all(store.pool())
    .await
    .expect("reads catalogue");
    // The harness's own ledger, and this one — not `public`.
    assert_eq!(
        schemas,
        vec![DEFAULT_SCHEMA.to_owned(), "stray_ledger".to_owned()]
    );

    let in_public: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'public'",
    )
    .fetch_one(store.pool())
    .await
    .expect("reads catalogue");
    assert_eq!(in_public, 0, "the DDL followed the pool, not the store");
}

/// oxsum change (not upstream): two ledgers on one pool, in two schemas. A pool of one
/// connection makes every statement after the first reuse the same backend, so a pin that
/// did not follow the transaction would show up here as one ledger reading the other's rows.
#[tokio::test]
async fn one_pool_serves_two_ledgers_without_leaking() {
    let h = Harness::start().await;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&h.url)
        .await
        .expect("connects");

    let a = PostgresStore::<2>::new(pool.clone(), LedgerId::new("pool-a").expect("valid"))
        .in_schema("pool_a_ledger");
    let b = PostgresStore::<2>::new(pool.clone(), LedgerId::new("pool-b").expect("valid"))
        .in_schema("pool_b_ledger");
    a.migrate().await.expect("migrates a");
    b.migrate().await.expect("migrates b");
    for record in h.accounts.records() {
        a.register_account(&record).await.expect("registers");
        b.register_account(&record).await.expect("registers");
    }

    let entry = h.entry(b"pool-a-1", 100);
    let id = entry.id();
    a.append(&EntryBatch::single(entry))
        .await
        .expect("appends to a");

    // Interleaved through one connection: b's reads cannot see a's rows.
    assert_eq!(a.len().await.expect("counts"), 1);
    assert_eq!(b.len().await.expect("counts"), 0);
    assert!(b.get(id).await.expect("reads").is_none());
    assert!(a.get(id).await.expect("reads").is_some());

    b.append(&EntryBatch::single(h.entry(b"pool-b-1", 250)))
        .await
        .expect("appends to b");
    assert_eq!(a.len().await.expect("counts"), 1);
    assert_eq!(b.len().await.expect("counts"), 1);
    // The pins belong to the transactions, not to the pool's connections: back to a.
    assert_eq!(a.head().await.expect("reads").size, 1);
    assert_eq!(b.head().await.expect("reads").size, 1);
}

/// Handles survive a restart: a second store over the same database rebuilds the
/// registry from stored bindings rather than reissuing them.
#[tokio::test]
async fn a_reopened_ledger_keeps_its_account_handles() {
    let h = Harness::start().await;
    let before = h.store.accounts().await.expect("reads");
    let original = AccountRegistry::from_records(before).expect("rebuilds");

    // Reopen the same database with a fresh store, as a restart would.
    let reopened = PostgresStore::<2>::connect(&h.url, h.store.ledger().clone())
        .await
        .expect("reconnects");
    let rebuilt =
        AccountRegistry::from_records(reopened.accounts().await.expect("reads")).expect("rebuilds");

    assert_eq!(rebuilt.commitment(), original.commitment());
    for record in original.records() {
        assert_eq!(
            rebuilt.get(record.id).map(|a| &a.path),
            Some(&record.account.path)
        );
    }
}

/// The schema is a default, not a policy: a database that belongs to the ledger
/// alone can keep the tables in `public`.
#[tokio::test]
async fn the_ledger_can_live_in_public() {
    let h = Harness::start().await;

    // A second, independent database, opened with a schema of the caller's choosing.
    let url = h
        .url
        .replace(h.url.rsplit('/').next().expect("database name"), "postgres");
    let store = PostgresStore::<2>::connect_with(
        &url,
        LedgerId::new("in-public").expect("valid"),
        "public",
    )
    .await
    .expect("connects");
    assert_eq!(store.schema(), "public");
    store.migrate().await.expect("schema applies");

    let names: Vec<String> = sqlx::query_scalar(
        "SELECT table_schema::text FROM information_schema.tables WHERE table_name = 'entries'",
    )
    .fetch_all(store.pool())
    .await
    .expect("reads catalogue");
    assert_eq!(names, vec!["public".to_owned()]);
}

/// oxsum change (not upstream): ledgers sharing one database in separate
/// schemas must not serialise each other's appends, while appends to one
/// ledger still do.
#[tokio::test]
async fn ledgers_in_one_database_do_not_share_an_append_lock() {
    use std::time::Duration;

    let h = Harness::start().await;
    let other = PostgresStore::<2>::connect_with(
        &h.url,
        LedgerId::new("pg-other").expect("valid"),
        "other_ledger",
    )
    .await
    .expect("connects");
    other.migrate().await.expect("schema applies");
    for record in h.accounts.records() {
        other.register_account(&record).await.expect("registers");
    }

    assert_ne!(h.store.append_lock(), other.append_lock());
    // The key follows the ledger, not the store: a second pool onto the same
    // ledger must contend on the same lock, or positions would collide.
    let reopened = PostgresStore::<2>::connect(&h.url, h.store.ledger().clone())
        .await
        .expect("reconnects");
    assert_eq!(reopened.append_lock(), h.store.append_lock());

    // Hold the first ledger's append lock, as a slow writer would.
    let mut held = h.store.pool().begin().await.expect("begins");
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(h.store.append_lock())
        .execute(&mut *held)
        .await
        .expect("locks");

    // The other ledger is not held up by it …
    tokio::time::timeout(
        Duration::from_secs(10),
        other.append(&EntryBatch::single(h.entry(b"other-ledger", 100))),
    )
    .await
    .expect("an unrelated ledger must not wait")
    .expect("appends");

    // … but the same ledger still waits for it.
    let blocked = {
        let store = h.store.clone();
        let entry = h.entry(b"same-ledger", 200);
        tokio::spawn(async move { store.append(&EntryBatch::single(entry)).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !blocked.is_finished(),
        "an append must wait for its own ledger's lock"
    );

    held.rollback().await.expect("releases");
    let recorded = tokio::time::timeout(Duration::from_secs(10), blocked)
        .await
        .expect("proceeds once released")
        .expect("task completes")
        .expect("appends");
    assert_eq!(recorded[0].require_index().expect("inline").get(), 0);
}
