//! Core integration tests for PR-3: real-time analytics, public pricing catalog,
//! and Business-scoped batch redemption codes.
#[path = "../support/integration.rs"]
mod setup;

use oxsum_core::{
    AnalyticsAlertKind, AnalyticsBreakdownBy, AnalyticsBreakdownQuery, AnalyticsBucket,
    AnalyticsSort, AnalyticsWindowKind, AnalyticsWindowQuery, BusinessMintRedemptionRequest,
    BusinessProfileRequest, BusinessRedemptionListQuery, Db, MarkupRoundingMode, NewUser, Price,
    ProviderChange, ProviderConnection, ProviderPriceInput, PublicBusinessProfile,
    RedemptionCodeStatus, SaleBookSyncOptions, SecretKey, Tenants, WalletError,
};
use serde_json::json;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

#[tokio::test]
async fn analytics_math_untracked_cost_separation_breakdown_and_alerts() {
    let Some(url) = oxsum_testkit::suite_db_url("analytics_core") else {
        return;
    };
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    let owner = setup::owner(&db).await;
    let secret = SecretKey::from_bytes([21; 32]);

    // Register two customers (owned automatically by the singleton Business).
    let cust_a = db
        .register(NewUser {
            email: format!("{}@example.com", Uuid::new_v4()),
            password: "analytics password 1".into(),
            organization_name: Some("Alpha Customer".into()),
        })
        .await
        .unwrap();
    let cust_b = db
        .register(NewUser {
            email: format!("{}@example.com", Uuid::new_v4()),
            password: "analytics password 2".into(),
            organization_name: Some("Beta Customer".into()),
        })
        .await
        .unwrap();

    // Unauthorized regular user cannot read Business analytics.
    let cust_login = db
        .login(&cust_a.user.email, "analytics password 1")
        .await
        .unwrap()
        .into_session();
    assert!(matches!(
        db.analytics_overview(&cust_login.token, &AnalyticsWindowQuery::default())
            .await,
        Err(WalletError::Forbidden(_))
    ));

    // Provision a channel with one active credential so gateway alerts/probes can reference it.
    db.change_business_provider(
        &owner,
        &Uuid::new_v4().to_string(),
        "setup analytics channel",
        &ProviderChange::Connection {
            config: ProviderConnection {
                name: "an-openai".into(),
                base_url: "https://provider.example/v1".into(),
                protocol: "openai".into(),
                api_keys: Some(vec!["not-a-live-provider-key".into()]),
                destination_policy: None,
                cloud_provider: None,
            },
        },
        &secret,
    )
    .await
    .unwrap();
    let credential_id: Uuid = sqlx::query_scalar(
        "SELECT cc.credential_id \
         FROM oxsum.channel_credentials cc \
         JOIN oxsum.channels c USING (channel_id) \
         WHERE c.name = 'an-openai' \
         LIMIT 1",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();

    let now = OffsetDateTime::now_utc();
    let t1 = now - Duration::hours(2);
    let t2 = now - Duration::minutes(30);

    // Turn 1 (cust_a, gpt-4o): settled WITH upstream cost, positive margin (2000 revenue - 1200 cost = +800).
    // Turn 2 (cust_a, gpt-4o): settled WITHOUT upstream cost (`NULL`), revenue 1000 -> untrackedCostTurns += 1.
    // Turn 3 (cust_b, loss-model): settled WITH negative margin (500 revenue - 900 cost = -400).
    // Turn 4 (cust_b, loss-model): errored turn -> errorRequests += 1.
    for (
        req_id,
        tenant_id,
        model,
        channel,
        in_tok,
        out_tok,
        cached_tok,
        charged,
        up_cost,
        status,
        at,
    ) in [
        (
            "an-req-1",
            &cust_a.organization.tenant_id,
            "gpt-4o",
            "an-openai",
            1000_i64,
            500_i64,
            200_i64,
            2_000_i64,
            Some(1_200_i64),
            "settled",
            t1,
        ),
        (
            "an-req-2",
            &cust_a.organization.tenant_id,
            "gpt-4o",
            "an-openai",
            400,
            100,
            0,
            1_000,
            None,
            "settled",
            t2,
        ),
        (
            "an-req-3",
            &cust_b.organization.tenant_id,
            "loss-model",
            "an-openai",
            500,
            200,
            50,
            500,
            Some(900),
            "settled",
            t2,
        ),
        (
            "an-req-4",
            &cust_b.organization.tenant_id,
            "loss-model",
            "an-openai",
            100,
            0,
            0,
            0,
            None,
            "errored",
            t2,
        ),
    ] {
        sqlx::query(
            "INSERT INTO oxsum.usage_records \
             (request_id, tenant_id, model, channel, price_version, kind, entry_id, \
              input_tokens, output_tokens, cached_tokens, charged_minor, freeze_minor, \
              upstream_cost_minor, status, settled_at) \
             VALUES ($1, $2, $3, $4, 1, 'usage', $5, $6, $7, $8, $9, $9, $10, $11, $12)",
        )
        .bind(req_id)
        .bind(tenant_id)
        .bind(model)
        .bind(channel)
        .bind(Uuid::new_v4())
        .bind(in_tok)
        .bind(out_tok)
        .bind(cached_tok)
        .bind(charged)
        .bind(up_cost)
        .bind(status)
        .bind(at)
        .execute(db.pool())
        .await
        .unwrap();
    }

    // Add 3+ more errors on an-openai (>25% ratio) to verify unhealthyChannel fallback heuristic too,
    // plus open hold, credited stripe deposit, exception deposit, quarantined alert, unhealthy probe.
    sqlx::query(
        "INSERT INTO oxsum.open_holds \
         (hold_key, tenant_id, request_id, model, channel, price_version, input_price, output_price, freeze_minor) \
         VALUES ($1, $2, $3, 'gpt-4o', 'an-openai', 1, 1000, 2000, 4_500)",
    )
    .bind(format!("req-{}:hold", Uuid::new_v4()))
    .bind(&cust_a.organization.tenant_id)
    .bind(Uuid::new_v4().to_string())
    .execute(db.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO oxsum.deposits \
         (deposit_id, organization_id, rail, payment_ref, amount_minor, status, entry_id) \
         VALUES ($1, $2, 'stripe', $3, 50_000, 'credited', $4), \
                ($5, $2, 'solana', $6, 10_000, 'underpaid', NULL)",
    )
    .bind(Uuid::new_v4())
    .bind(cust_a.organization.id)
    .bind(Uuid::new_v4().to_string())
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4().to_string())
    .execute(db.pool())
    .await
    .unwrap();

    sqlx::query("INSERT INTO oxsum.gateway_alerts (credential_id, reason) VALUES ($1, 'http_401')")
        .bind(credential_id)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO oxsum.gateway_probes (credential_id, model, state, status, latency_ms) \
         VALUES ($1, 'gpt-4o', 'cooldown', 429, 120)",
    )
    .bind(credential_id)
    .execute(db.pool())
    .await
    .unwrap();

    let overview = db
        .analytics_overview(&owner, &AnalyticsWindowQuery::default())
        .await
        .unwrap();
    assert_eq!(overview.total_revenue_minor, 3_500);
    assert_eq!(overview.tracked_revenue_minor, 2_500);
    assert_eq!(overview.upstream_cost_minor, 2_100);
    assert_eq!(overview.gross_margin_minor, 400);
    assert_eq!(overview.gross_margin_bps, Some(1600));
    assert_eq!(overview.untracked_cost_turns, 1);
    assert_eq!(overview.total_requests, 4);
    assert_eq!(overview.succeeded_requests, 3);
    assert_eq!(overview.error_requests, 1);
    assert_eq!(overview.total_input_tokens, 2_000);
    assert_eq!(overview.total_output_tokens, 800);
    assert_eq!(overview.total_cached_tokens, 250);
    assert_eq!(overview.collected_cash_minor, 50_000);
    assert_eq!(overview.active_customers, 2);
    assert_eq!(overview.current_open_hold_minor, 4_500);

    let ts = db
        .analytics_timeseries(
            &owner,
            &AnalyticsWindowQuery {
                window: AnalyticsWindowKind::Last7Days,
                from: None,
                to: None,
            },
            AnalyticsBucket::Hour,
        )
        .await
        .unwrap();
    assert!(!ts.points.is_empty());
    let sum_rev: i64 = ts.points.iter().map(|p| p.revenue_minor).sum();
    assert_eq!(sum_rev, 3_500);

    let by_model = db
        .analytics_breakdown(
            &owner,
            &AnalyticsBreakdownQuery {
                by: AnalyticsBreakdownBy::Model,
                window: AnalyticsWindowQuery::default(),
                sort: AnalyticsSort::MarginAsc,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(by_model.items.len(), 2);
    assert_eq!(by_model.items[0].key, "loss-model");
    assert!(by_model.items[0].negative_margin);
    assert_eq!(by_model.items[0].gross_margin_minor, -400);
    assert_eq!(by_model.items[1].key, "gpt-4o");
    assert!(!by_model.items[1].negative_margin);
    assert_eq!(by_model.items[1].untracked_cost_turns, 1);

    let by_customer = db
        .analytics_breakdown(
            &owner,
            &AnalyticsBreakdownQuery {
                by: AnalyticsBreakdownBy::Customer,
                window: AnalyticsWindowQuery::default(),
                sort: AnalyticsSort::MarginAsc,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(by_customer.items[0].label, "Beta Customer");
    assert!(by_customer.items[0].negative_margin);

    let alerts = db.analytics_alerts(&owner).await.unwrap();
    let kinds: Vec<_> = alerts.alerts.iter().map(|a| a.kind).collect();
    assert!(kinds.contains(&AnalyticsAlertKind::NegativeMarginModel));
    assert!(kinds.contains(&AnalyticsAlertKind::NegativeMarginCustomer));
    assert!(kinds.contains(&AnalyticsAlertKind::QuarantinedCredential));
    assert!(kinds.contains(&AnalyticsAlertKind::UnhealthyChannel));
    assert!(kinds.contains(&AnalyticsAlertKind::MissingSupplierCost));
    assert!(kinds.contains(&AnalyticsAlertKind::PendingBacklog));
}

#[tokio::test]
async fn public_pricing_catalog_and_business_redemptions_workflow() {
    let Some(url) = oxsum_testkit::suite_db_url("analytics_catalog_redemptions") else {
        return;
    };
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    let owner = setup::owner(&db).await;
    let secret = SecretKey::from_bytes([22; 32]);
    let defaults = PublicBusinessProfile::default();

    // 1. Disabled by default -> returns None (`404` on HTTP).
    assert!(
        db.public_pricing_catalog(&defaults)
            .await
            .unwrap()
            .is_none()
    );

    // Add a channel price with upstream cost and sync into default sale book.
    db.change_business_provider(
        &owner,
        &Uuid::new_v4().to_string(),
        "setup public channel",
        &ProviderChange::Connection {
            config: ProviderConnection {
                name: "pub-openai".into(),
                base_url: "https://provider.example/v1".into(),
                protocol: "openai".into(),
                api_keys: Some(vec!["not-a-live-provider-key".into()]),
                destination_policy: None,
                cloud_provider: None,
            },
        },
        &secret,
    )
    .await
    .unwrap();
    let base_price: Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 2_000_000,
        "maxOutputTokens": 4096,
        "upstream": {
            "inputPricePerMillion": 500_000,
            "outputPricePerMillion": 1_000_000
        }
    }))
    .unwrap();
    db.change_business_provider(
        &owner,
        &Uuid::new_v4().to_string(),
        "sync model to default book",
        &ProviderChange::Price {
            channel: "pub-openai".into(),
            config: Box::new(ProviderPriceInput {
                model: "gpt-4o".into(),
                price: Some(base_price),
                weight: 100,
                apply_preset_cost: false,
                sync_to_default_sale_book: Some(SaleBookSyncOptions {
                    markup_bps: 15_000,
                    rounding_mode: MarkupRoundingMode::Ceil,
                    discount_percent: 0,
                    auto_publish: true,
                }),
            }),
        },
        &secret,
    )
    .await
    .unwrap();

    // Enable public catalog via business profile update.
    db.set_business_profile(
        &owner,
        &BusinessProfileRequest {
            idempotency_key: "enable-public-catalog".into(),
            reason: "publish pricing".into(),
            expected_revision: 0,
            branding: PublicBusinessProfile {
                name: "Public Shop".into(),
                public_catalog_enabled: true,
                ..PublicBusinessProfile::default()
            },
        },
    )
    .await
    .unwrap();

    let catalog = db.public_pricing_catalog(&defaults).await.unwrap().unwrap();
    assert_eq!(catalog.business.name, "Public Shop");
    assert_eq!(catalog.currency, "USD");
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].model, "gpt-4o");
    assert!(catalog.models[0].sale_price.price().upstream.is_none());
    let serialized = serde_json::to_value(&catalog).unwrap();
    assert!(
        serialized["models"][0]["salePrice"]
            .get("upstream")
            .is_none()
    );

    // 2. Business-scoped batch redemption mint, replay, list, and customer redeem conservation.
    let mint_req = BusinessMintRedemptionRequest {
        idempotency_key: "mint-batch-1".into(),
        reason: "card shop stock".into(),
        count: 2,
        amount_minor: 5_000_000,
        expires_at: None,
        label: Some("Launch Batch".into()),
    };
    let minted = db
        .business_mint_redemption_codes(&owner, &mint_req)
        .await
        .unwrap();
    assert!(!minted.replayed);
    assert_eq!(minted.codes.len(), 2);
    assert!(minted.codes[0].starts_with("oxr-"));

    let replayed = db
        .business_mint_redemption_codes(&owner, &mint_req)
        .await
        .unwrap();
    assert!(replayed.replayed);
    assert_eq!(replayed.batch_id, minted.batch_id);
    assert!(replayed.codes.is_empty());

    let mut conflict = mint_req.clone();
    conflict.amount_minor = 6_000_000;
    assert!(matches!(
        db.business_mint_redemption_codes(&owner, &conflict).await,
        Err(WalletError::Conflict(_))
    ));

    // Customer redeems first code and balance conservation holds.
    let customer = db
        .register(NewUser {
            email: format!("{}@example.com", Uuid::new_v4()),
            password: "redeem user password".into(),
            organization_name: None,
        })
        .await
        .unwrap();
    let tenants = Tenants::for_database(&db);
    let wallet = tenants.get(&customer.organization.tenant_id).await.unwrap();
    let redeemed = db
        .redeem_code(
            &wallet,
            customer.organization.id,
            &minted.codes[0],
            OffsetDateTime::now_utc().date(),
        )
        .await
        .unwrap();
    assert_eq!(redeemed.amount_minor, 5_000_000);
    assert_eq!(wallet.available().await.unwrap(), 5_000_000);

    let listed = db
        .business_list_redemption_codes(
            &owner,
            &BusinessRedemptionListQuery {
                batch_id: Some(minted.batch_id),
                status: None,
                limit: Some(50),
                offset: Some(0),
            },
        )
        .await
        .unwrap();
    assert_eq!(listed.batches.len(), 1);
    assert_eq!(listed.batches[0].active_count, 1);
    assert_eq!(listed.batches[0].redeemed_count, 1);
    assert_eq!(listed.total_codes, 2);
    assert!(
        listed
            .codes
            .iter()
            .any(|c| c.status == RedemptionCodeStatus::Redeemed
                && c.redeemed_by_organization_id == Some(customer.organization.id))
    );
}
