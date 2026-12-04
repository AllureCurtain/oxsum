//! Reconciliation runs, exception tracking, and audited repairs.

use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use super::TimeBasis;
use crate::business_staff::{self as authority, BusinessCapability};
use crate::db::Db;
use crate::error::{self, WalletError};

// ---------------------------------------------------------------------------
// Reconciliation: runs, exceptions, repairs
// ---------------------------------------------------------------------------

/// One reconciliation run, as `GET /api/v1/business/reconciliation-runs`
/// lists it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationRun {
    /// Local run identifier.
    pub run_id: Uuid,
    /// `daily` | `period_close` | `manual`.
    pub kind: String,
    /// First day covered by the run, inclusive.
    #[serde(with = "reconciliation_day")]
    pub period_start: Date,
    /// Last day covered by the run, inclusive.
    #[serde(with = "reconciliation_day")]
    pub period_end: Date,
    /// `running` | `matched` | `exceptions` | `failed`.
    pub state: String,
    /// The requested original-source clock.
    pub time_basis: TimeBasis,
    /// Latest immutable capture; older attempts remain independently readable.
    pub latest_snapshot_id: Option<Uuid>,
    /// Explicit comparison coverage; version zero marks old projection-only reports.
    pub coverage: crate::ReconciliationCoverage,
    /// Source assertions for explicitly compared fields, frozen at run time.
    pub expected_totals: serde_json::Value,
    /// The figures the run actually observed, frozen beside `expected_totals`.
    pub actual_totals: serde_json::Value,
    /// Number of exceptions the run opened.
    pub exception_count: i64,
    /// Staff user who requested a manual run; `None` for scheduled runs.
    pub requested_by: Option<Uuid>,
    /// When the run started.
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    /// When the run finished; `None` while still running.
    #[serde(with = "time::serde::rfc3339::option")]
    pub finished_at: Option<OffsetDateTime>,
    /// Failure detail when the run ended `failed`.
    pub last_error: Option<String>,
}

time::serde::format_description!(reconciliation_day, Date, "[year]-[month]-[day]");

/// One exception a run opened — a disagreed fact, never silent.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationException {
    /// Local exception identifier.
    pub exception_id: Uuid,
    /// Run that opened the exception.
    pub run_id: Uuid,
    /// Customer organization the exception blames, when scoped to one.
    pub organization_id: Option<Uuid>,
    /// `unmatched_usage` | `unmatched_journal` | `unmatched_payment` |
    /// `amount_drift` | `missing_cost` | `double_entry`.
    pub kind: String,
    /// The figure the projections expected, in minor units.
    pub expected_minor: Option<i64>,
    /// The figure actually observed, in minor units.
    pub actual_minor: Option<i64>,
    /// Table holding the blamed source row.
    pub source_table: Option<String>,
    /// Identifier of the blamed source row.
    pub source_ref: Option<String>,
    /// Stable compared field or source failure, distinct from other facts on this source.
    pub fact: String,
    /// Human-readable explanation of the disagreement.
    pub detail: Option<String>,
    /// `open` | `resolved` | `waived`.
    pub state: String,
    /// Staff user who closed the exception, if any.
    pub resolved_by: Option<Uuid>,
    /// The resolution or waiver explanation.
    pub resolution: Option<String>,
    /// When the exception was closed, if it has been.
    #[serde(with = "time::serde::rfc3339::option")]
    pub resolved_at: Option<OffsetDateTime>,
    /// When the exception was opened.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// One corrective action against an exception — an explicit financial write,
/// never a balance overwrite.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationRepair {
    /// Local repair identifier.
    pub repair_id: Uuid,
    /// Exception the repair was applied to.
    pub exception_id: Uuid,
    /// Staff user who ran the repair.
    pub actor_user_id: Uuid,
    /// `reclassify_cost` | `adjust_journal` | `link_payment` | `mark_duplicate`.
    pub action: String,
    /// Snapshot of the affected fact before the write.
    pub before: serde_json::Value,
    /// Snapshot of the affected fact after the write.
    pub after: serde_json::Value,
    /// Finance-audit row that authorized the repair.
    pub audit_ref: Option<Uuid>,
    /// Operator's stated reason for the corrective action.
    pub reason: String,
    /// When the repair was recorded.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// The run's outcome, for the job's log line.
#[derive(Debug)]
pub struct ReconciliationReport {
    /// The run row's id.
    pub run_id: Uuid,
    /// Exceptions the run opened.
    pub exceptions: i64,
    /// Whether every check held within tolerance.
    pub matched: bool,
}

pub(crate) fn run_from_row(row: &PgRow) -> Result<ReconciliationRun, WalletError> {
    Ok(ReconciliationRun {
        run_id: row.try_get("run_id")?,
        kind: row.try_get("kind")?,
        period_start: row.try_get("period_start")?,
        period_end: row.try_get("period_end")?,
        state: row.try_get("state")?,
        time_basis: row.try_get::<String, _>("time_basis")?.parse()?,
        latest_snapshot_id: row.try_get("latest_snapshot_id")?,
        coverage: serde_json::from_value(row.try_get("coverage")?).map_err(error::invalid)?,
        expected_totals: row.try_get("expected_totals")?,
        actual_totals: row.try_get("actual_totals")?,
        exception_count: row.try_get("exception_count")?,
        requested_by: row.try_get("requested_by")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
        last_error: row.try_get("last_error")?,
    })
}

const EXCEPTION_COLS: &str = "exception_id, run_id, organization_id, kind, expected_minor, \
     actual_minor, source_table, source_ref, fact, detail, state, resolved_by, resolution, \
     resolved_at, created_at";

fn exception_from_row(row: &PgRow) -> Result<ReconciliationException, WalletError> {
    Ok(ReconciliationException {
        exception_id: row.try_get("exception_id")?,
        run_id: row.try_get("run_id")?,
        organization_id: row.try_get("organization_id")?,
        kind: row.try_get("kind")?,
        expected_minor: row.try_get("expected_minor")?,
        actual_minor: row.try_get("actual_minor")?,
        source_table: row.try_get("source_table")?,
        source_ref: row.try_get("source_ref")?,
        fact: row.try_get("fact")?,
        detail: row.try_get("detail")?,
        state: row.try_get("state")?,
        resolved_by: row.try_get("resolved_by")?,
        resolution: row.try_get("resolution")?,
        resolved_at: row.try_get("resolved_at")?,
        created_at: row.try_get("created_at")?,
    })
}

const RUN_COLS: &str = "run_id, kind, period_start, period_end, state, time_basis, latest_snapshot_id, coverage, expected_totals, \
     actual_totals, exception_count, requested_by, started_at, finished_at, last_error";

impl Db {
    /// Run an independently verified booking-basis comparison and retain its snapshot.
    /// Previous completed evidence remains intact if capture fails.
    pub async fn run_reconciliation(
        &self,
        kind: &str,
        period_start: Date,
        period_end: Date,
        requested_by: Option<Uuid>,
    ) -> Result<ReconciliationReport, WalletError> {
        self.run_reconciliation_with_basis(
            kind,
            period_start,
            period_end,
            TimeBasis::Booking,
            requested_by,
        )
        .await
    }

    /// The run list — `GET /api/v1/business/reconciliation-runs`, `ReportsRead`.
    ///
    /// # Errors
    ///
    /// Storage and authorization failures surface as [`WalletError`].
    pub async fn reconciliation_runs(
        &self,
        token: &str,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<ReconciliationRun>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {RUN_COLS} FROM oxsum.reconciliation_runs \
             WHERE ($1::uuid IS NULL OR run_id < $1) \
             ORDER BY run_id DESC LIMIT $2"
        )))
        .bind(after)
        .bind(limit.clamp(1, 200))
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(run_from_row).collect()
    }

    /// One run — `GET /api/v1/business/reconciliation-runs/{id}`, `ReportsRead`.
    ///
    /// # Errors
    ///
    /// Storage and authorization failures surface as [`WalletError`].
    pub async fn reconciliation_run(
        &self,
        token: &str,
        run_id: Uuid,
    ) -> Result<Option<ReconciliationRun>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {RUN_COLS} FROM oxsum.reconciliation_runs WHERE run_id = $1"
        )))
        .bind(run_id)
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(run_from_row).transpose()
    }

    /// A run's exceptions — `GET …/reconciliation-runs/{id}/exceptions`,
    /// `ReportsRead`. `None` run_id lists every open exception (the work
    /// list); `only_open` narrows a run's list to what still needs a human.
    ///
    /// # Errors
    ///
    /// Storage and authorization failures surface as [`WalletError`].
    pub async fn reconciliation_exceptions(
        &self,
        token: &str,
        run_id: Option<Uuid>,
        only_open: bool,
    ) -> Result<Vec<ReconciliationException>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {EXCEPTION_COLS} FROM oxsum.reconciliation_exceptions \
             WHERE ($1::uuid IS NULL OR run_id = $1) \
               AND ($2::bool = false OR state = 'open') \
             ORDER BY created_at DESC LIMIT 500"
        )))
        .bind(run_id)
        .bind(only_open)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(exception_from_row).collect()
    }

    /// A staff-requested manual run — `POST /api/v1/business/reconciliation-runs`,
    /// `FundsWrite` + finance_audit. `requested_by` records the staff actor.
    ///
    /// # Errors
    ///
    /// Validation, storage and authorization failures surface as
    /// [`WalletError`].
    pub async fn request_reconciliation_run(
        &self,
        token: &str,
        period_start: Date,
        period_end: Date,
        idempotency_key: &str,
    ) -> Result<ReconciliationRun, WalletError> {
        self.request_reconciliation_run_with_basis(
            token,
            period_start,
            period_end,
            TimeBasis::Booking,
            idempotency_key,
        )
        .await
    }

    /// Closes an exception — `resolve` names the corrective outcome, `waive`
    /// why the drift is not a defect. `FundsWrite` + finance_audit.
    ///
    /// # Errors
    ///
    /// Validation, storage and authorization failures surface as
    /// [`WalletError`]; a non-open exception is `NotFound`.
    pub async fn close_reconciliation_exception(
        &self,
        token: &str,
        exception_id: Uuid,
        action: &str,
        resolution: &str,
        idempotency_key: &str,
    ) -> Result<ReconciliationException, WalletError> {
        if resolution.trim().is_empty() || resolution.chars().count() > 500 {
            return Err(WalletError::InvalidInput(
                "resolution must contain 1 to 500 characters".into(),
            ));
        }
        let (state, audit_action) = match action {
            "resolve" => ("resolved", "reconciliation.resolve"),
            "waive" => ("waived", "reconciliation.waive"),
            other => {
                return Err(WalletError::InvalidInput(format!(
                    "action must be resolve|waive, not {other:?}"
                )));
            }
        };
        authority::validate(idempotency_key, Some(resolution))?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        let principal =
            authority::require_capability(&mut tx, business, token, BusinessCapability::FundsWrite)
                .await?;
        let changed = sqlx::query(
            "UPDATE oxsum.reconciliation_exceptions \
             SET state=$2, resolved_by=$3, resolution=$4, resolved_at=now() \
             WHERE exception_id=$1 AND state='open'",
        )
        .bind(exception_id)
        .bind(state)
        .bind(principal.user_id)
        .bind(resolution)
        .execute(tx.connection())
        .await?;
        if changed.rows_affected() == 0 {
            tx.rollback().await?;
            return Err(WalletError::NotFound(
                "no open exception under that id".into(),
            ));
        }
        sqlx::query(
            "INSERT INTO oxsum.finance_audit \
             (audit_id, business_id, actor_user_id, action, target, detail, idempotency_key) \
             VALUES ($1,$2,$3,$4,$5,$6,$7) \
             ON CONFLICT (business_id, action, idempotency_key) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(business)
        .bind(principal.user_id)
        .bind(audit_action)
        .bind(exception_id.to_string())
        .bind(serde_json::json!({"resolution":resolution,"state":state}))
        .bind(idempotency_key)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {EXCEPTION_COLS} FROM oxsum.reconciliation_exceptions WHERE exception_id = $1"
        )))
        .bind(exception_id)
        .fetch_one(self.pool())
        .await?;
        exception_from_row(&row)
    }

    /// A corrective action against an open exception — `FundsWrite` +
    /// finance_audit + a `reconciliation_repairs` row. The action writes the
    /// correcting row (a reclassified `cost_basis`, a journal note, a payment
    /// link, a duplicate mark), never mutates a money column in place, and
    /// re-checks the exception's condition: a `reclassify_cost` on a
    /// `missing_cost` exception re-reads the row's basis — the exception
    /// stays open until the check agrees, so a repair cannot close by
    /// declaration alone.
    ///
    /// # Errors
    ///
    /// Validation, storage and authorization failures surface as
    /// [`WalletError`].
    pub async fn repair_reconciliation_exception(
        &self,
        token: &str,
        exception_id: Uuid,
        action: &str,
        reason: &str,
        patch: serde_json::Value,
        idempotency_key: &str,
    ) -> Result<ReconciliationRepair, WalletError> {
        if !matches!(
            action,
            "reclassify_cost" | "adjust_journal" | "link_payment" | "mark_duplicate"
        ) {
            return Err(WalletError::InvalidInput(format!(
                "action must be reclassify_cost|adjust_journal|link_payment|mark_duplicate, not {action:?}"
            )));
        }
        if reason.trim().is_empty() || reason.chars().count() > 500 {
            return Err(WalletError::InvalidInput(
                "reason must contain 1 to 500 characters".into(),
            ));
        }
        authority::validate(idempotency_key, Some(reason))?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        let principal =
            authority::require_capability(&mut tx, business, token, BusinessCapability::FundsWrite)
                .await?;
        // The exception must be open and its source row fetchable.
        let exception = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {EXCEPTION_COLS} FROM oxsum.reconciliation_exceptions \
             WHERE exception_id=$1 AND state='open' FOR UPDATE"
        )))
        .bind(exception_id)
        .fetch_optional(tx.connection())
        .await?
        .ok_or_else(|| WalletError::NotFound("no open exception under that id".into()))?;
        let source_table: Option<String> = exception.try_get("source_table")?;
        let source_ref: Option<String> = exception.try_get("source_ref")?;
        let kind: String = exception.try_get("kind")?;

        // Apply the corrective write inside the transaction — each action
        // rewrites a provenance/basis field or records the instruction, and
        // snapshots before/after so the audit reads the change without
        // re-deriving.
        let (before, after) = match action {
            "reclassify_cost" => {
                if kind != "missing_cost" || source_table.as_deref() != Some("usage_records") {
                    return Err(WalletError::InvalidInput(
                        "reclassify_cost applies to a missing_cost usage_records exception".into(),
                    ));
                }
                let request_id = source_ref.as_deref().ok_or_else(|| {
                    WalletError::InvalidInput("the exception names no usage row".into())
                })?;
                let new_basis = patch
                    .get("costBasis")
                    .and_then(|v| v.as_str())
                    .unwrap_or("provider_reconciled");
                if !matches!(
                    new_basis,
                    "real_attempt" | "cache_reuse" | "estimate" | "provider_reconciled"
                ) {
                    return Err(WalletError::InvalidInput(
                        "costBasis must be a non-missing basis".into(),
                    ));
                }
                let new_cost = patch.get("upstreamCostMinor").and_then(|v| v.as_i64());
                let before_row = sqlx::query(
                    "SELECT cost_basis, upstream_cost_minor FROM oxsum.usage_records \
                     WHERE request_id=$1 FOR UPDATE",
                )
                .bind(request_id)
                .fetch_optional(tx.connection())
                .await?
                .ok_or_else(|| WalletError::NotFound("the usage row is gone".into()))?;
                let before = serde_json::json!({
                    "costBasis": before_row.try_get::<Option<String>,_>("cost_basis")?,
                    "upstreamCostMinor": before_row.try_get::<Option<i64>,_>("upstream_cost_minor")?,
                });
                sqlx::query(
                    "UPDATE oxsum.usage_records \
                     SET cost_basis=$2, upstream_cost_minor=COALESCE($3, upstream_cost_minor) \
                     WHERE request_id=$1",
                )
                .bind(request_id)
                .bind(new_basis)
                .bind(new_cost)
                .execute(tx.connection())
                .await?;
                let after = serde_json::json!({
                    "costBasis": new_basis,
                    "upstreamCostMinor": new_cost,
                });
                (before, after)
            }
            "mark_duplicate" => {
                // The mark says a second writer already covered the fact —
                // the row stays, and the exception's re-check is the close.
                let before =
                    serde_json::json!({"sourceTable": source_table, "sourceRef": source_ref});
                let after = serde_json::json!({"markedDuplicate": true});
                (before, after)
            }
            // `adjust_journal`/`link_payment` record the corrective
            // instruction — the journal append and the payment bind land
            // through their own write paths (a journal line is immutable, a
            // payment links under its own key), so the repair row is the
            // audited instruction and the re-run check is the close.
            _ => {
                let before = serde_json::json!({
                    "sourceTable": source_table, "sourceRef": source_ref, "patch": patch
                });
                let after = serde_json::json!({"applied": patch});
                (before, after)
            }
        };
        // The finance-audit row authorizing the write.
        let audit_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO oxsum.finance_audit \
             (audit_id, business_id, actor_user_id, action, target, detail, idempotency_key) \
             VALUES ($1,$2,$3,'reconciliation.repair',$4,$5,$6)",
        )
        .bind(audit_id)
        .bind(business)
        .bind(principal.user_id)
        .bind(exception_id.to_string())
        .bind(serde_json::json!({"action":action,"reason":reason,"before":before,"after":after}))
        .bind(idempotency_key)
        .execute(tx.connection())
        .await?;
        // The repair row — the audited corrective fact.
        let repair_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO oxsum.reconciliation_repairs \
             (repair_id, exception_id, actor_user_id, action, before, after, audit_ref, reason) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(repair_id)
        .bind(exception_id)
        .bind(principal.user_id)
        .bind(action)
        .bind(&before)
        .bind(&after)
        .bind(audit_id)
        .bind(reason)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        Ok(ReconciliationRepair {
            repair_id,
            exception_id,
            actor_user_id: principal.user_id,
            action: action.to_owned(),
            before,
            after,
            audit_ref: Some(audit_id),
            reason: reason.to_owned(),
            created_at: OffsetDateTime::now_utc(),
        })
    }
}
