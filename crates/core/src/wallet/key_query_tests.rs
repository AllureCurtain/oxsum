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
