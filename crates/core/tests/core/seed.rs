//! The demo seed (issue #164), against real PostgreSQL.
//!
//! Requires DATABASE_URL, see docs/development.md. Without it the tests skip instead of
//! failing, so a bare `cargo test` still passes.
//!
//! `seed_demo` writes the world a first `docker compose up` should show: the demo
//! user and a second member under a budget, keys with and without constraints,
//! deposits and top-ups, a month of settled turns the verifier can read back,
//! one hold still in flight, and a finalized statement for the month that just
//! ended. The demo email is the whole idempotency check — a second run writes
//! nothing.

use oxsum_core::{DEMO_EMAIL, Db, MEMBER_EMAIL, Price, SecretKey, SettlementKind, Tenants};
use uuid::Uuid;

/// Each seed case gets a fresh database, preserving prior financial history.
async fn db(case: &str) -> Option<Db> {
    let url = oxsum_testkit::suite_db_url(case)?;
    let db = Db::connect(&url, 5).await.unwrap();
    db.migrate().await.unwrap();
    Some(db)
}

/// A channel and two priced models for the seeded turns to bill under — the
/// test deployment serves what `oxsum seed` finds in the catalog.
async fn serve_models(db: &Db) {
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let channel = format!("seed-{suffix}");
    db.set_channel(
        &channel,
        "https://upstream.example/v1",
        "sk-seed-channel",
        "openai",
        &SecretKey::from_bytes([7; 32]),
    )
    .await
    .unwrap();
    // Model names ride the channel suffix — a model belongs to exactly one
    // channel, so fixed names would collide with an earlier run's leftovers.
    for (model, input, output) in [
        (format!("seed-mini-{suffix}"), 500i64, 2_000i64),
        (format!("seed-pro-{suffix}"), 5_000i64, 15_000i64),
    ] {
        let model = model.as_str();
        db.append_price(
            &channel,
            model,
            Price {
                input_price_per_million: input,
                output_price_per_million: output,
                media: None,
                max_output_tokens: 8_192,
                cache_read_price_per_million: Some(input / 10),
                cache_write_5m_price_per_million: None,
                cache_write_1h_price_per_million: None,
                reasoning_price_per_million: Some(output * 3),
                cost_per_request: Some(10),
                upstream: Some(oxsum_core::UpstreamPrices {
                    input_price_per_million: Some(input / 2),
                    output_price_per_million: Some(output / 2),
                    cache_read_price_per_million: None,
                    cache_write_5m_price_per_million: None,
                    cache_write_1h_price_per_million: None,
                    reasoning_price_per_million: None,
                    cost_per_request: None,
                }),
                mode: Default::default(),
                rules: Vec::new(),
            },
            100,
        )
        .await
        .unwrap();
    }
}

/// The demo world's own organization, for assertions that name it.
async fn demo_org(db: &Db) -> (Uuid, String) {
    sqlx::query_as::<_, (Uuid, String)>(
        "SELECT o.organization_id, o.tenant_id FROM oxsum.organizations o \
         JOIN oxsum.memberships m USING (organization_id) \
         JOIN oxsum.users u USING (user_id) \
         WHERE u.email_normalized = $1",
    )
    .bind(DEMO_EMAIL)
    .fetch_one(db.pool())
    .await
    .expect("the demo organization exists")
}

#[tokio::test]
async fn the_seed_populates_a_believable_world() {
    let Some(db) = db("seed_world").await else {
        return;
    };
    serve_models(&db).await;

    let report = db.seed_demo().await.unwrap();
    assert!(report.created);
    assert_eq!(report.email, DEMO_EMAIL);
    assert_eq!(report.member_email, MEMBER_EMAIL);
    assert!(report.api_secret.is_some(), "the first key prints once");
    assert!(report.turns > 0);
    assert!(report.topped_up_minor > report.spent_minor);

    // The printed secret authenticates — the report's promise is real.
    let secret = report.api_secret.as_deref().unwrap();
    let (organization, _) = db.authenticate(secret).await.unwrap().unwrap();
    assert_eq!(organization.id, demo_org(&db).await.0);

    // Members: the owner, plus the seeded member under a budget.
    let members = db.members(organization.id).await.unwrap();
    assert_eq!(members.len(), 2);
    let member = members
        .iter()
        .find(|m| m.email == MEMBER_EMAIL)
        .expect("the member is on the organization");
    assert!(member.budget_limit_minor.is_some());

    // The wallet shows the deposits minus the settled spend, and the in-flight
    // hold keeps part of the balance reserved.
    let wallet = Tenants::new(db.pool().clone())
        .get(&organization.tenant_id)
        .await
        .unwrap();
    assert_eq!(
        wallet.settled().await.unwrap(),
        report.topped_up_minor - report.spent_minor,
        "the settled balance is what the top-ups left after the seeded spend"
    );
    assert!(wallet.available().await.unwrap() > 0);
    assert!(
        wallet.reserved().await.unwrap() > 0,
        "the open hold freezes"
    );

    // The requests page reads settled turns back — every seeded kind present.
    // recent_requests is capped at one page (limit clamps to 100), and the seeded
    // history now covers this month plus the whole previous one, so it can hold
    // more turns than one page returns. Walk the pages to the end instead.
    let mut requests = Vec::new();
    let mut cursor = None;
    loop {
        let page = wallet.requests_page(cursor, 100).await.unwrap();
        cursor = page.next_cursor;
        requests.extend(page.rows);
        if cursor.is_none() {
            break;
        }
    }
    assert!(requests.len() as i64 >= report.turns);
    let kinds: Vec<SettlementKind> = requests.iter().map(|r| r.kind).collect();
    assert!(kinds.contains(&SettlementKind::Usage));
    assert!(kinds.contains(&SettlementKind::Capped));
    assert!(kinds.contains(&SettlementKind::Unpriced));

    // The usage rollup feeds the usage page over the seeded days.
    let today = time::OffsetDateTime::now_utc().date();
    // The seeded history spans this month plus the whole previous one — wider
    // than the 40-day window a fixed lookback would need, so take it explicitly.
    let days = db
        .usage_daily(
            &organization.tenant_id,
            today - time::Duration::days(62),
            today,
            &oxsum_core::CustomerRecordScope {
                key_ids: None,
                include_unattributed: true,
            },
        )
        .await
        .unwrap();
    assert!(days.len() > 10, "the rollup spans the seeded history");
    assert!(days.iter().map(|d| d.turns).sum::<i64>() >= report.turns);

    // Last month's statement stands finalized.
    assert!(report.statement.is_some());
    let statements = db.organization_statements(organization.id).await.unwrap();
    assert!(
        statements
            .iter()
            .any(|s| Some(s.period.as_str()) == report.statement.as_deref())
    );
}

#[tokio::test]
async fn a_second_seed_writes_nothing() {
    let Some(db) = db("seed_replay").await else {
        return;
    };

    let first = db.seed_demo().await.unwrap();
    assert!(first.created, "the first run populates");
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.usage_records")
        .fetch_one(db.pool())
        .await
        .unwrap();

    let second = db.seed_demo().await.unwrap();
    assert!(!second.created, "the demo email makes the run a no-op");
    assert!(second.api_secret.is_none());
    assert_eq!(second.turns, 0);

    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.usage_records")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(before, after, "nothing new lands on a rerun");
}
