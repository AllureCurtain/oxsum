//! Guard against repeated history scans in scoped admission and budget reads.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use sqlx::Row;
use time::macros::date;

use super::{KEY_ADMISSION_TOTALS_SQL, KEY_COMMITTED_SQL, KEY_OPEN_HOLDS_SQL};
use crate::{Db, KeyConstraints, NewUser, Tenants, Wallet};

fn assert_history_scanned_once(plan: &serde_json::Value) -> (usize, usize) {
    let mut scans = 0;
    let mut event_scans = 0;
    if plan["Relation Name"] == "financial_evidence_facts" {
        scans += 1;
        assert!(
            plan["Actual Loops"].as_u64().unwrap() <= 1,
            "an admission must not rescan customer history for each posting: {plan}"
        );
    }
    if plan["CTE Name"] == "key_events" {
        event_scans += 1;
        assert!(
            plan["Actual Loops"].as_u64().unwrap() <= 1,
            "an admission must not rescan selected events for each customer posting: {plan}"
        );
    }
    if let Some(children) = plan["Plans"].as_array() {
        for child in children {
            let (facts, events) = assert_history_scanned_once(child);
            scans += facts;
            event_scans += events;
        }
    }
    (scans, event_scans)
}

async fn customer(db: &Db, name: &str) -> (Arc<Wallet>, crate::ActingKey) {
    let registration = db
        .register(NewUser {
            email: format!("{name}@example.test"),
            password: "isolated query regression password".into(),
            organization_name: None,
        })
        .await
        .unwrap();
    let wallet = Tenants::new(db.pool().clone())
        .get(&registration.organization.tenant_id)
        .await
        .unwrap();
    let (_, key) = db
        .authenticate(&registration.api_key.secret)
        .await
        .unwrap()
        .unwrap();
    wallet
        .top_up("funding", 10_000, date!(2026 - 11 - 30))
        .await
        .unwrap();
    (wallet, key)
}

#[tokio::test]
async fn admission_and_budget_read_actor_history_once() {
    let Some(url) = oxsum_testkit::suite_db_url("key_query_plan") else {
        return;
    };
    let db = Db::connect(&url, 8).await.unwrap();
    db.migrate().await.unwrap();
    let (wallet, key) = customer(&db, "hot").await;
    let (foreign, foreign_key) = customer(&db, "foreign").await;
    for index in 0..16 {
        let hold = format!("hold-{index}");
        wallet
            .hold_for_key(&key, None, &hold, "", 3, date!(2026 - 11 - 30), None)
            .await
            .unwrap();
        if index % 2 == 0 {
            wallet
                .settle(&hold, "", 2, date!(2026 - 11 - 30))
                .await
                .unwrap();
        }
    }
    // The selected actor owns a tenth of this customer's history, as in the
    // screening population. A one-key fixture cannot expose a plan that starts
    // with every customer posting before repeatedly scanning selected events.
    for sibling in 0..9 {
        let created = db
            .create_key(
                wallet.store.scope.customer,
                None,
                None,
                None,
                KeyConstraints::default(),
            )
            .await
            .unwrap();
        let (_, sibling_key) = db.authenticate(&created.secret).await.unwrap().unwrap();
        for index in 0..16 {
            let hold = format!("sibling-{sibling}-{index}");
            wallet
                .hold_for_key(
                    &sibling_key,
                    None,
                    &hold,
                    "",
                    3,
                    date!(2026 - 11 - 30),
                    None,
                )
                .await
                .unwrap();
            if index % 2 == 0 {
                wallet
                    .settle(&hold, "", 2, date!(2026 - 11 - 30))
                    .await
                    .unwrap();
            }
        }
    }
    foreign
        .hold_for_key(
            &foreign_key,
            None,
            "foreign-hold",
            "",
            7,
            date!(2026 - 11 - 30),
            None,
        )
        .await
        .unwrap();
    let mut connection = db.pool().acquire().await.unwrap();
    assert_eq!(
        wallet
            .key_open_holds_in(&mut connection, &key.key_id)
            .await
            .unwrap(),
        8
    );
    assert_eq!(wallet.key_committed(&key.key_id).await.unwrap(), 40);
    assert_eq!(
        wallet
            .key_admission_totals_in(&mut connection, &key.key_id, None)
            .await
            .unwrap(),
        (40, 8)
    );
    assert_eq!(
        wallet
            .key_admission_totals_in(&mut connection, &key.key_id, Some(date!(2026 - 12 - 01)),)
            .await
            .unwrap(),
        (24, 8)
    );
    db.update_key_constraints(
        wallet.store.scope.customer,
        key.key_id,
        crate::KeyScope::Organization,
        KeyConstraints {
            spend_limit_minor: Some(10_000),
            max_concurrent_holds: Some(16),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .unwrap();
    let mut operation = crate::FinancialOp::begin(db.pool()).await.unwrap();
    wallet
        .authorize_key_snapshot_in(
            &mut operation,
            &key,
            None,
            1,
            date!(2026 - 11 - 30),
            None,
            false,
        )
        .await
        .unwrap();
    operation.rollback().await.unwrap();
    assert_eq!(wallet.key_committed(&foreign_key.key_id).await.unwrap(), 0);
    let windows = wallet
        .key_committed_windows(&[
            (key.key_id, Some(date!(2026 - 12 - 01))),
            (foreign_key.key_id, None),
        ])
        .await
        .unwrap();
    assert_eq!(windows[&key.key_id], 24, "pending holds span date windows");
    assert_eq!(windows[&foreign_key.key_id], 0);
    // Exercise a permitted account-first nested-loop plan explicitly. The
    // default planner can mask the old repeated scan in a small fixture.
    for (mode, nested) in [
        ("force_custom_plan", false),
        ("force_generic_plan", false),
        ("force_custom_plan", true),
        ("force_generic_plan", true),
    ] {
        let collapse = if nested { "1" } else { "8" };
        let alternative_joins = if nested { "off" } else { "on" };
        let setting = format!(
            "SELECT set_config('plan_cache_mode','{mode}',false), \
             set_config('join_collapse_limit','{collapse}',false), \
             set_config('enable_hashjoin','{alternative_joins}',false), \
             set_config('enable_mergejoin','{alternative_joins}',false)"
        );
        sqlx::query(sqlx::AssertSqlSafe(setting))
            .execute(&mut *connection)
            .await
            .unwrap();
        for (sql, has_window, has_open_accounts) in [
            (KEY_OPEN_HOLDS_SQL, false, false),
            (KEY_COMMITTED_SQL, true, false),
            (KEY_ADMISSION_TOTALS_SQL, true, true),
        ] {
            let query = format!("EXPLAIN (ANALYZE, FORMAT JSON) {sql}");
            let mut query = sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(if has_window {
                    vec![0_i32, 1, 4]
                } else {
                    vec![0_i32, 1, 2, 4]
                })
                .bind(key.key_id.simple().to_string());
            if has_window {
                query = query.bind(None::<time::Date>);
            }
            query = query
                .bind(wallet.store.scope.business)
                .bind(wallet.store.scope.customer);
            if has_open_accounts {
                query = query.bind(vec![0_i32, 1, 2, 4]);
            }
            let row = query.fetch_one(&mut *connection).await.unwrap();
            let plan: serde_json::Value = row.try_get(0).unwrap();
            assert_eq!(assert_history_scanned_once(&plan[0]["Plan"]), (1, 1));
        }
    }
    sqlx::query("RESET plan_cache_mode")
        .execute(&mut *connection)
        .await
        .unwrap();
    for setting in [
        "RESET join_collapse_limit",
        "RESET enable_hashjoin",
        "RESET enable_mergejoin",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(setting))
            .execute(&mut *connection)
            .await
            .unwrap();
    }
    drop(connection);
    db.stop_accounting().await.unwrap();
}

/// Run the retained scan SQL directly: the evidence-history aggregation the
/// admission reads computed before the projection. The projection's readers
/// must answer exactly what these compute over the same books.
async fn scan_committed(
    conn: &mut sqlx::PgConnection,
    business: uuid::Uuid,
    customer: uuid::Uuid,
    actor: &str,
    since: Option<time::Date>,
) -> i64 {
    sqlx::query_scalar(KEY_COMMITTED_SQL)
        .bind(vec![0_i32, 1, 4])
        .bind(actor)
        .bind(since)
        .bind(business)
        .bind(customer)
        .fetch_one(&mut *conn)
        .await
        .unwrap()
}

async fn scan_open_holds(
    conn: &mut sqlx::PgConnection,
    business: uuid::Uuid,
    customer: uuid::Uuid,
    actor: &str,
) -> i64 {
    sqlx::query_scalar(KEY_OPEN_HOLDS_SQL)
        .bind(vec![0_i32, 1, 2, 4])
        .bind(actor)
        .bind(business)
        .bind(customer)
        .fetch_one(&mut *conn)
        .await
        .unwrap()
}

async fn scan_totals(
    conn: &mut sqlx::PgConnection,
    business: uuid::Uuid,
    customer: uuid::Uuid,
    actor: &str,
    since: Option<time::Date>,
) -> (i64, i64) {
    let row = sqlx::query(KEY_ADMISSION_TOTALS_SQL)
        .bind(vec![0_i32, 1, 4])
        .bind(actor)
        .bind(since)
        .bind(business)
        .bind(customer)
        .bind(vec![0_i32, 1, 2, 4])
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    (
        row.try_get::<i64, _>("committed").unwrap(),
        row.try_get::<i64, _>("open_holds").unwrap(),
    )
}

/// The commit-maintained projection answers exactly what the evidence scan
/// computes, for every actor and every budget window, over a history that
/// mixes holds and settlements across the promo, bonus, wallet and credit
/// pools, several booking dates, partial releases, an unattributed hold, a
/// foreign customer and actors with no history at all. This is the invariant
/// the hot-path readers rely on: the scan is the oracle, the projection is
/// the optimization, and money answers must never differ (screening v9).
#[tokio::test]
async fn projection_matches_scan_oracle() {
    let Some(url) = oxsum_testkit::suite_db_url("projection_oracle") else {
        return;
    };
    let db = Db::connect(&url, 8).await.unwrap();
    db.migrate().await.unwrap();
    let registration = db
        .register(NewUser {
            email: "projection-oracle@example.test".into(),
            password: "projection oracle password".into(),
            organization_name: None,
        })
        .await
        .unwrap();
    let org = registration.organization.tenant_id.clone();
    let wallet = Tenants::new(db.pool().clone()).get(&org).await.unwrap();
    let business = wallet.store.scope.business;
    let customer = wallet.store.scope.customer;
    // Small pools on purpose: the holds below split across promo, bonus,
    // wallet and the credit line, exercising every hold-side purpose.
    wallet
        .top_up("oracle-fund", 20, date!(2026 - 11 - 20))
        .await
        .unwrap();
    wallet
        .adjust("oracle-bonus", "grant", 30, date!(2026 - 11 - 20))
        .await
        .unwrap();
    db.grant_promo_lot(
        &wallet,
        org.parse().unwrap(),
        "admin",
        "oracle-promo",
        10,
        None,
        date!(2026 - 11 - 20),
    )
    .await
    .unwrap();
    wallet
        .set_credit_limit("oracle-credit", 50, date!(2026 - 11 - 20))
        .await
        .unwrap();

    let mut actors = Vec::new();
    let mut keys = Vec::new();
    for _ in 0..2 {
        let created = db
            .create_key(customer, None, None, None, KeyConstraints::default())
            .await
            .unwrap();
        let (_, acting) = db.authenticate(&created.secret).await.unwrap().unwrap();
        actors.push(acting.key_id.as_simple().to_string());
        keys.push(acting);
    }
    let (key_a, key_b) = (keys[0].clone(), keys[1].clone());
    let (actor_a, actor_b) = (actors[0].clone(), actors[1].clone());

    // Hold 62 with empty-ish pools: promo 10 + bonus 30 + wallet 20 + credit 2.
    wallet
        .hold_for_key(&key_a, None, "oa-1", "", 62, date!(2026 - 11 - 21), None)
        .await
        .unwrap();
    wallet
        .hold_for_key(&key_a, None, "oa-2", "", 20, date!(2026 - 11 - 22), None)
        .await
        .unwrap();
    wallet
        .settle("oa-1", "", 40, date!(2026 - 11 - 24))
        .await
        .unwrap();
    wallet
        .settle("oa-2", "", 18, date!(2026 - 11 - 26))
        .await
        .unwrap();
    wallet
        .hold_for_key(&key_b, None, "ob-1", "", 12, date!(2026 - 11 - 22), None)
        .await
        .unwrap();
    wallet
        .settle("ob-1", "", 5, date!(2026 - 11 - 25))
        .await
        .unwrap();
    // Unattributed history and foreign noise must never enter either answer.
    wallet
        .hold("oa-noise", "", 8, date!(2026 - 11 - 23))
        .await
        .unwrap();
    let foreign_registration = db
        .register(NewUser {
            email: "projection-oracle-foreign@example.test".into(),
            password: "projection oracle foreign password".into(),
            organization_name: None,
        })
        .await
        .unwrap();
    let foreign = Tenants::new(db.pool().clone())
        .get(&foreign_registration.organization.tenant_id)
        .await
        .unwrap();
    foreign
        .top_up("oracle-foreign-fund", 100, date!(2026 - 11 - 21))
        .await
        .unwrap();
    foreign
        .hold("foreign-noise", "", 9, date!(2026 - 11 - 23))
        .await
        .unwrap();

    let mut conn = db.pool().acquire().await.unwrap();
    let windows = [
        None,
        Some(date!(2026 - 11 - 20)),
        Some(date!(2026 - 11 - 25)),
        Some(date!(2026 - 11 - 27)),
    ];
    let mut saw_positive = false;
    let mut window_differed = false;
    for actor in [&actor_a, &actor_b] {
        let mut unwindowed = None;
        for since in windows {
            let scanned = scan_committed(&mut conn, business, customer, actor, since).await;
            let projected = wallet
                .key_committed_in(&mut conn, &uuid::Uuid::parse_str(actor).unwrap(), since)
                .await
                .unwrap();
            assert_eq!(
                projected, scanned,
                "key_committed_in diverged from the scan for {actor} since {since:?}"
            );
            let scanned_totals = scan_totals(&mut conn, business, customer, actor, since).await;
            let projected_totals = wallet
                .key_admission_totals_in(&mut conn, &uuid::Uuid::parse_str(actor).unwrap(), since)
                .await
                .unwrap();
            assert_eq!(
                projected_totals, scanned_totals,
                "key_admission_totals_in diverged from the scan for {actor} since {since:?}"
            );
            if since.is_none() {
                unwindowed = Some(scanned);
                saw_positive |= scanned > 0;
            } else if unwindowed.is_some_and(|full| scanned < full) {
                window_differed = true;
            }
        }
        let scanned_open = scan_open_holds(&mut conn, business, customer, actor).await;
        let projected_open = wallet
            .key_open_holds_in(&mut conn, &uuid::Uuid::parse_str(actor).unwrap())
            .await
            .unwrap();
        assert_eq!(
            projected_open, scanned_open,
            "key_open_holds_in diverged from the scan for {actor}"
        );
    }
    assert!(saw_positive, "the fixture must commit nonzero spend");
    assert!(
        window_differed,
        "the fixture must exercise the settled-entry window filter"
    );
    // A key that never posted is zero in both readings, not an absent-row error.
    let fresh = uuid::Uuid::new_v4();
    let fresh_actor = fresh.as_simple().to_string();
    assert_eq!(
        scan_committed(&mut conn, business, customer, &fresh_actor, None).await,
        0
    );
    assert_eq!(
        scan_open_holds(&mut conn, business, customer, &fresh_actor).await,
        0
    );
    assert_eq!(
        wallet
            .key_committed_in(&mut conn, &fresh, None)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        wallet.key_open_holds_in(&mut conn, &fresh).await.unwrap(),
        0
    );
    assert_eq!(
        wallet
            .key_admission_totals_in(&mut conn, &fresh, None)
            .await
            .unwrap(),
        scan_totals(&mut conn, business, customer, &fresh_actor, None).await
    );
    // The batched windows read agrees with the per-key projection reads.
    let batch = wallet
        .key_committed_windows(&[
            (key_a.key_id, None),
            (key_b.key_id, Some(date!(2026 - 11 - 25))),
            (fresh, Some(date!(2026 - 11 - 25))),
        ])
        .await
        .unwrap();
    for (id, since) in [
        (key_a.key_id, None),
        (key_b.key_id, Some(date!(2026 - 11 - 25))),
        (fresh, Some(date!(2026 - 11 - 25))),
    ] {
        assert_eq!(
            batch[&id],
            wallet
                .key_committed_in(&mut conn, &id, since)
                .await
                .unwrap(),
            "key_committed_windows diverged from the per-key read"
        );
    }
    drop(conn);
    db.stop_accounting().await.unwrap();
}
