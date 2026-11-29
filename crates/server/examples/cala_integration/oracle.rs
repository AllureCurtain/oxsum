//! Fixture-derived integer oracle, immutable ledger reads and independent proofs.
use super::dataset::Account;
use super::load::Sample;
use super::support::{self, Lines, Result, Settings};
use oxsum_core::{Db, Wallet};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub async fn wait_drain(db: &Db) -> Result<()> {
    let start = Instant::now();
    loop {
        let n:i64=sqlx::query_scalar("SELECT count(*) FROM oxsum.request_operations WHERE state NOT IN ('succeeded','failed','cancelled','timed_out')").fetch_one(db.pool()).await?;
        if n == 0 {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(2220) {
            return Err("drain exceeded 30-minute hold timeout + job lease + worker allowance (2220s); preserve database".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
pub async fn balances(db: &Db, accounts: &[Account]) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    for account in accounts {
        let wallet = Wallet::open_existing(db.pool().clone(), &account.tenant).await?;
        rows.push(json!({"customer_id":account.id,"available":wallet.available().await?,"reserved":wallet.reserved().await?}));
    }
    Ok(rows)
}
fn expected_charge(
    direct: bool,
    receipts: usize,
    completed: bool,
    usage: Option<&Value>,
) -> Option<i64> {
    if direct || receipts == 0 {
        return Some(0);
    }
    // Provider receipt alone does not prove that billable evidence arrived.
    // Match raw reported components to the independent fixture, never a charge.
    if completed
        || usage
            .is_some_and(|u| u["provider_input_tokens"] == 128 && u["provider_output_tokens"] == 64)
    {
        Some(support::CHARGE)
    } else {
        None
    }
}
pub async fn audit(
    db: &Db,
    accounts: &[Account],
    cfg: &Settings,
    samples: &[Sample],
    initial: &[Value],
) -> Result<Value> {
    let operations: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(o) FROM oxsum.request_operations o ORDER BY created_at,operation_id",
    )
    .fetch_all(db.pool())
    .await?;
    let attempts: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(a) FROM oxsum.request_attempts a ORDER BY started_at,attempt_id",
    )
    .fetch_all(db.pool())
    .await?;
    let usage: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(u) FROM oxsum.usage_records u ORDER BY settled_at,request_id",
    )
    .fetch_all(db.pool())
    .await?;
    let recovery:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('operation_id',operation_id,'closed_at',closed_at,'close_reason',close_reason,'supplier_cost_minor',supplier_cost_minor,'observed',observed,'terminal_observation',terminal_observation,'lookup_attempts',lookup_attempts) FROM oxsum.usage_recovery").fetch_all(db.pool()).await?;
    for (name, rows) in [
        ("operations.ndjson", &operations),
        ("attempts.ndjson", &attempts),
        ("usage.ndjson", &usage),
        ("recovery.ndjson", &recovery),
    ] {
        let out = Lines::new(&cfg.output.join(name))?;
        for row in rows {
            out.push(row)?;
        }
    }
    let mock: Vec<Value> = std::fs::read_to_string(cfg.output.join("mock-receipts.ndjson"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    let operations_by_id: BTreeMap<_, _> = operations
        .iter()
        .filter_map(|v| Some((v["operation_id"].as_str()?, v)))
        .collect();
    let usage_by_id: BTreeMap<_, _> = usage
        .iter()
        .filter_map(|v| Some((v["request_id"].as_str()?, v)))
        .collect();
    let mut attempts_by_id = BTreeMap::<&str, Vec<&Value>>::new();
    for v in &attempts {
        attempts_by_id
            .entry(v["operation_id"].as_str().ok_or("attempt parent missing")?)
            .or_default()
            .push(v);
    }
    let mut seen = BTreeMap::<String, usize>::new();
    for v in &mock {
        *seen
            .entry(v["request_id"].as_str().ok_or("mock id missing")?.into())
            .or_default() += 1;
    }
    let mut checks = Vec::new();
    let mut errors = Vec::new();
    let mut inconclusive = Vec::new();
    let mut unresolved = vec![false; accounts.len()];
    let mut expected = vec![0_i64; accounts.len()];
    let mut warm = vec![0_i64; accounts.len()];
    let mut proofs = Vec::new();
    let proof_rows = Lines::new(&cfg.output.join("proofs.ndjson"))?;
    let history_rows = Lines::new(&cfg.output.join("accounting-history.ndjson"))?;
    let signing = oxsum_core::signing_key([8; 32])?;
    for sample in samples {
        let receipts = seen.remove(&sample.request_id).unwrap_or(0);
        let operation = sample
            .operation_id
            .as_ref()
            .and_then(|id| operations_by_id.get(id.as_str()).copied());
        let recorded_usage = operation
            .and_then(|op| op["operation_id"].as_str())
            .and_then(|id| usage_by_id.get(id).copied());
        let charge = expected_charge(
            cfg.direct,
            receipts,
            sample.outcome == "completed",
            recorded_usage,
        );
        if let Some(charge) = charge {
            expected[sample.customer] += charge;
            if sample.phase == "warmup" {
                warm[sample.customer] += charge;
            }
        } else {
            unresolved[sample.customer] = true;
            inconclusive.push(format!("request {} interrupted before independently matched usage; manual policy review required", sample.request_id));
        }
        let mut valid = receipts <= 1 && (sample.submitted_us.is_some() || receipts == 0);
        let mut ledger_charge = None;
        if cfg.direct {
            valid &= operation.is_none();
        } else if let Some(op) = operation {
            let id = op["operation_id"].as_str().ok_or("operation id missing")?;
            let attempts = attempts_by_id.get(id).cloned().unwrap_or_default();
            let records: Vec<_> = usage_by_id.get(id).into_iter().copied().collect();
            valid &= op["organization_id"] == accounts[sample.customer].id.to_string()
                && op["key_id"] == accounts[sample.customer].keys[sample.key].id.to_string()
                && charge.is_none_or(|value| op["charged_minor"] == value)
                && attempts.len() <= 1
                && receipts <= attempts.len()
                && records.len() == 1
                && matches!(
                    op["state"].as_str(),
                    Some("succeeded" | "failed" | "cancelled" | "timed_out")
                );
            if matches!(op["outcome_kind"].as_str(), Some("swept" | "timed_out")) {
                valid = false;
            }
            if charge == Some(support::CHARGE) {
                valid &= records.first().is_some_and(|u| {
                    u["input_tokens"] == 128
                        && u["output_tokens"] == 64
                        && u["charged_minor"] == 192
                        && u["upstream_cost_minor"].is_null()
                });
                let wallet =
                    Wallet::open_existing(db.pool().clone(), &accounts[sample.customer].tenant)
                        .await?;
                if let Some(hold) = op["hold_key"].as_str() {
                    let record = wallet.settled_record(hold).await?;
                    ledger_charge = record.as_ref().map(|r| r.charged);
                    valid &= record.is_some_and(|r| {
                        r.charged == 192
                            && r.input_tokens == 128
                            && r.output_tokens == 64
                            && r.input_price == 1_000_000
                            && r.output_price == 1_000_000
                            && r.subscription.is_none()
                            && r.cache.is_none()
                    });
                    {
                        let entry = oxsum_core::entry_id_for(&oxsum_core::settlement_key_for(hold));
                        let bundle = wallet
                            .receipt_proof(entry, Some(&signing))
                            .await?
                            .ok_or("settlement proof absent")?;
                        let hash = bundle.entry.content_hash();
                        let bytes = serde_json::to_string(&bundle)?;
                        let verified = oxsum_verify::verify_bundle(&bytes, &hash)?;
                        let arithmetic = format!(
                            "{:?}",
                            oxsum_verify::verify_charge(bundle.entry.description().as_str())
                        );
                        let price_binding = oxsum_verify::verify_price_head(&bytes).is_ok();
                        valid &= arithmetic == "Recomputed" && price_binding;
                        proof_rows.push(
                            &json!({"bundle":bundle,"expected_hash":hash,"verified":verified,"arithmetic":arithmetic,"price_binding":price_binding,
                            "scope":"inclusion and content integrity; no external witness or provider-truth claim"}),
                        )?;
                        valid &= verified;
                        proofs.push(json!({"request_id":sample.request_id,"class":"successful-192-minor","verified":verified}));
                    }
                } else {
                    valid = false;
                }
                if sample.outcome == "completed" {
                    valid &= op["state"] == "succeeded";
                }
            }
        } else {
            valid &= charge == Some(0);
        }
        if sample.outcome == "completed" {
            valid &= receipts == 1;
        }
        if !valid {
            errors.push(format!(
                "request {} failed independent outcome check",
                sample.request_id
            ));
        }
        checks.push(json!({"request_id":sample.request_id,"operation_id":sample.operation_id,"customer":sample.customer,
            "expected_charge":charge,"ledger_charge":ledger_charge,"provider_receipts":receipts,"passed":valid && charge.is_some(),"inconclusive":charge.is_none()}));
    }
    if !seen.is_empty() {
        errors.push("provider observed unscheduled requests".into());
    }
    let mapped: std::collections::HashSet<_> = samples
        .iter()
        .filter_map(|s| s.operation_id.as_deref())
        .collect();
    if operations
        .iter()
        .any(|o| !mapped.contains(o["operation_id"].as_str().unwrap_or("")))
    {
        errors.push("unmapped durable operations".into());
    }
    let final_balances = balances(db, accounts).await?;
    let mut customers = Vec::new();
    for (i, balance) in final_balances.iter().enumerate() {
        verify_history(db, &accounts[i], expected[i], &history_rows).await?;
        let expect = support::FUNDING - expected[i];
        let delta = initial[i]["available"]
            .as_i64()
            .ok_or("initial balance missing")?
            - balance["available"]
                .as_i64()
                .ok_or("final balance missing")?;
        let valid = balance["reserved"] == 0
            && initial[i]["reserved"] == 0
            && (unresolved[i]
                || (balance["available"] == expect
                    && initial[i]["available"] == support::FUNDING - warm[i]
                    && delta == expected[i] - warm[i]));
        if !valid {
            errors.push(format!("customer {i} balance or reservation drift"));
        }
        customers.push(
            json!({"customer_id":accounts[i].id,"expected_final":if unresolved[i] {None} else {Some(expect)},"actual":balance,
            "measurement_start":initial[i],"measured_charge":if unresolved[i] {None} else {Some(expected[i]-warm[i])},"passed":valid && !unresolved[i],"inconclusive":unresolved[i]}),
        );
    }
    let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
        .fetch_one(db.pool())
        .await?;
    let pending: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.usage_recovery WHERE closed_at IS NULL")
            .fetch_one(db.pool())
            .await?;
    if holds != 0 || pending != 0 {
        errors.push("leaked reservation or pending recovery".into());
    }
    let result = json!({"passed":errors.is_empty() && inconclusive.is_empty(),"status":if !errors.is_empty() {"failed"} else if !inconclusive.is_empty() {"inconclusive"} else {"passed"},"errors":errors,"inconclusive":inconclusive,"customers":customers,"operations":checks,"proofs":proofs,
        "open_holds":holds,"pending_recovery":pending,"supplier_cost":{"configured":"unknown; no wholesale price fixture","known_zero_is_not_assumed":true},
        "funding":{"wallet":true,"subscription":"not provisioned in performance fixture; C1 coverage separately","promotion":"not provisioned in performance fixture; C1 coverage separately"}});
    support::write_json(&cfg.output.join("financial-oracle.json"), &result)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_provider_receipt_does_not_imply_billable_usage() {
        assert_eq!(expected_charge(false, 1, false, None), None);
        assert_eq!(expected_charge(false, 1, true, None), Some(192));
        assert_eq!(expected_charge(false, 0, false, None), Some(0));
        let charge_only = json!({"charged_minor": 192});
        assert_eq!(expected_charge(false, 1, false, Some(&charge_only)), None);
        let raw =
            json!({"provider_input_tokens":128,"provider_output_tokens":64,"charged_minor":0});
        assert_eq!(expected_charge(false, 1, false, Some(&raw)), Some(192));
    }
}

async fn verify_history(db: &Db, account: &Account, charged: i64, output: &Lines) -> Result<()> {
    use doubleentry::storage::postgres::PostgresStore;
    use doubleentry::{Cursor, LedgerId, LedgerStore};
    let ledger = LedgerId::new(format!("tenant-{}", account.tenant))?;
    let store = PostgresStore::<6>::new(db.pool().clone(), ledger)
        .in_schema(&format!("ledger_{}", account.tenant));
    let paths: BTreeMap<_, _> = store
        .accounts()
        .await?
        .into_iter()
        .map(|r| (r.id.index(), r.account.path.to_string()))
        .collect();
    let head = store.head().await?;
    let mut tree = doubleentry::merkle::MerkleAccumulator::default();
    let mut ids = std::collections::HashSet::new();
    let mut totals = BTreeMap::<(String, String), i64>::new();
    let mut cursor = Cursor::start();
    loop {
        let page = store.page(cursor).await?;
        for row in page.records {
            if row.require_index()?.get() != tree.size()
                || row.content_hash != row.entry.content_hash()
                || !ids.insert(row.entry.id())
            {
                return Err("legacy complete history identity/hash mismatch".into());
            }
            tree.push(row.content_hash);
            for leg in row.entry.postings() {
                let minor = leg.amount.to_minor();
                let signed = if leg.direction.is_credit() {
                    minor
                } else {
                    -minor
                };
                let total = totals
                    .entry((paths[&leg.account.index()].clone(), leg.layer.to_string()))
                    .or_default();
                *total = total.checked_add(signed).ok_or("legacy history overflow")?;
            }
            output.push(&json!({"customer_id":account.id,"index":row.require_index()?.get(),"entry":row.entry,"hash":row.content_hash}))?;
        }
        match page.next {
            Some(next) => cursor = next,
            None => break,
        }
    }
    if tree.size() != head.size || tree.root() != head.root {
        return Err("legacy full prefix root mismatch".into());
    }
    for ((path, layer), value) in &totals {
        let expected = match (path.as_str(), layer.as_str()) {
            (_, "pending") => 0,
            ("Assets:Cash", "settled") => -support::FUNDING,
            ("Liabilities:Wallet", "settled") => support::FUNDING - charged,
            ("Income:Usage", "settled") => charged,
            _ => 0,
        };
        if *value != expected {
            return Err(format!(
                "legacy history balance mismatch {path}/{layer}: {value} != {expected}"
            )
            .into());
        }
    }
    if !totals.contains_key(&("Assets:Cash".into(), "settled".into()))
        || !totals.contains_key(&("Liabilities:Wallet".into(), "settled".into()))
    {
        return Err("legacy opening funding missing".into());
    }
    output.push(&json!({"customer_id":account.id,"verified_head":head}))?;
    Ok(())
}
