//! Evidence bundle minting, artifact assembly, and persisted bundle reads.

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    Collector, EvidenceBundle, EvidenceBundleRow, EvidenceKind, EvidenceManifestV1,
    MAX_PERIOD_DAYS, SCOPE_COVERED, application_publication, canonicalize, corrections,
    evidence_manifest_digest, evidence_scope, hex_bytes, invalid,
};
use crate::db::Db;
use crate::error::WalletError;
use crate::wallet::Wallet;
use doubleentry::{EntryId, Hash};

impl Db {
    /// Mints a period evidence bundle for `organization` over `[from, to]` —
    /// or replays the standing one: the marker's ledger idempotency and the
    /// table's unique index make one bundle per `(organization, span)` ever.
    ///
    /// `to` must be a fully ended UTC day — the same discipline a usage
    /// report applies, because the manifest commits a complete artifact set
    /// and an open day can still book rows the bundle would omit. The span
    /// is bounded to `MAX_PERIOD_DAYS` so a mis-typed `from` cannot mint
    /// an unbounded scan.
    ///
    /// `wallet` is the organization's open ledger; `include_upstream_cost`
    /// is the deployment's `OXSUM_EVIDENCE_UPSTREAM_COST` opt-in — off, the
    /// usage artifacts carry no `upstreamCostMinor`. `key` signs the bundle's
    /// head on deployments that sign heads; `None` leaves the signature
    /// fields absent.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] for a malformed span, an open `to`, or
    /// an over-long span; storage and ledger failures surface as
    /// [`WalletError`].
    #[allow(clippy::too_many_arguments)]
    pub async fn mint_period_evidence(
        &self,
        wallet: &Wallet,
        organization_id: Uuid,
        tenant_id: &str,
        from: time::Date,
        to: time::Date,
        include_upstream_cost: bool,
        key: Option<&crate::HeadSigningKey>,
    ) -> Result<EvidenceBundleRow, WalletError> {
        if from > to {
            return Err(invalid("`from` must not be after `to`"));
        }
        if (to - from).whole_days() >= MAX_PERIOD_DAYS {
            return Err(invalid("the span may not exceed 366 days"));
        }
        if to >= OffsetDateTime::now_utc().date() {
            return Err(invalid(
                "`to` must be a fully ended day — a bundle attests a complete period",
            ));
        }

        // A replay reads back the standing row rather than minting a second
        // manifest — the UNIQUE on the scope and the marker's idempotency key
        // are the same rule.
        if let Some(existing) = self
            .evidence_bundle_by_period(organization_id, from, to)
            .await?
        {
            return Ok(existing);
        }

        let mut collector = Collector::new(organization_id, include_upstream_cost);
        self.collect_usage_records(&mut collector, tenant_id, from, to)
            .await?;
        self.collect_plan_statements(&mut collector, organization_id)
            .await?;
        self.collect_orders_and_adjustments(&mut collector, organization_id, from, to)
            .await?;
        self.collect_day_seals(&mut collector, organization_id, tenant_id, from, to)
            .await?;
        self.commit_bundle(
            wallet,
            collector,
            EvidenceKind::Period,
            Some(from),
            Some(to),
            None,
            key,
        )
        .await
    }

    /// Mints a statement evidence bundle: the one `plan_statements` row, its
    /// lines, the journal it wraps, and every adjustment/entry that touched it.
    ///
    /// The statement must belong to the organization and be a real document —
    /// `open` rows exist only inside the close transaction, and a foreign or
    /// missing id is `NotFound`, never a cross-customer read.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] for a statement the organization does not own;
    /// storage and ledger failures surface as [`WalletError`].
    pub async fn mint_statement_evidence(
        &self,
        wallet: &Wallet,
        organization_id: Uuid,
        tenant_id: &str,
        statement_id: Uuid,
        include_upstream_cost: bool,
        key: Option<&crate::HeadSigningKey>,
    ) -> Result<EvidenceBundleRow, WalletError> {
        if let Some(existing) = self
            .evidence_bundle_by_statement(organization_id, statement_id)
            .await?
        {
            return Ok(existing);
        }
        let statement = self
            .plan_statement(organization_id, statement_id)
            .await?
            .ok_or_else(|| WalletError::NotFound("the statement does not exist".into()))?;

        let mut collector = Collector::new(organization_id, include_upstream_cost);
        self.collect_one_statement(&mut collector, &statement)
            .await?;
        self.collect_statement_relations(&mut collector, &statement)
            .await?;
        self.collect_day_seals_for_statement(&mut collector, tenant_id, &statement)
            .await?;
        self.commit_bundle(
            wallet,
            collector,
            EvidenceKind::Statement,
            None,
            None,
            Some(statement_id),
            key,
        )
        .await
    }

    /// The usage rows settled in `[from, to]` — the customer-facing figures
    /// plus the redaction-aware cost fields.
    pub(super) async fn collect_usage_records(
        &self,
        collector: &mut Collector,
        tenant_id: &str,
        from: time::Date,
        to: time::Date,
    ) -> Result<(), WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        if collector.bounded {
            let sizes:Vec<i64>=sqlx::query_scalar("SELECT octet_length(to_jsonb(u)::text)::bigint FROM oxsum.usage_records u JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$4) e ON e.entry_id=u.entry_id WHERE u.tenant_id=$1 AND e.booking_date >= $2 AND e.booking_date <= $3 AND u.status='settled' ORDER BY e.log_index LIMIT 1001")
                .bind(tenant_id).bind(from).bind(to).bind(tenant_id)
        .fetch_all(tx.connection()).await?;
            application_publication::check_sizes(&sizes)?;
        }
        let rows = sqlx::query("SELECT u.request_id, u.entry_id, u.model, u.channel, u.price_version, u.kind, \
                    u.charged_minor, u.freeze_minor, u.input_tokens, u.output_tokens, \
                    u.cached_tokens, u.reasoning_tokens, u.end_user, u.service_tier, \
                    u.event_type, u.cost_basis, u.upstream_cost_minor, u.status, u.settled_at \
             FROM oxsum.usage_records u \
             JOIN (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$5) e ON e.entry_id = u.entry_id \
             WHERE u.tenant_id = $1 AND e.booking_date >= $2 AND e.booking_date <= $3 \
               AND u.status = 'settled' \
             ORDER BY e.log_index LIMIT $4")
        .bind(tenant_id)
        .bind(from)
        .bind(to)
        .bind(collector.row_limit())
        .bind(tenant_id)
        .fetch_all(tx.connection())
        .await?;
        tx.commit().await?;
        collector.check_rows(rows.len())?;
        for row in &rows {
            let entry_id: Uuid = row.try_get("entry_id")?;
            let settled_at: OffsetDateTime = row.try_get("settled_at")?;
            let mut artifact = serde_json::json!({
                "v": 1,
                "requestId": row.try_get::<String, _>("request_id")?,
                "entryId": entry_id.to_string(),
                "model": row.try_get::<String, _>("model")?,
                "channel": row.try_get::<String, _>("channel")?,
                "priceVersion": row.try_get::<i64, _>("price_version")?,
                "kind": row.try_get::<String, _>("kind")?,
                "chargedMinor": row.try_get::<i64, _>("charged_minor")?,
                "freezeMinor": row.try_get::<i64, _>("freeze_minor")?,
                "inputTokens": row.try_get::<i64, _>("input_tokens")?,
                "outputTokens": row.try_get::<i64, _>("output_tokens")?,
                "cachedTokens": row.try_get::<i64, _>("cached_tokens")?,
                "reasoningTokens": row.try_get::<i64, _>("reasoning_tokens")?,
                "status": row.try_get::<String, _>("status")?,
                "endUser": row.try_get::<Option<String>, _>("end_user")?,
                "serviceTier": row.try_get::<Option<String>, _>("service_tier")?,
                "eventType": row.try_get::<Option<String>, _>("event_type")?,
                "costBasis": row.try_get::<Option<String>, _>("cost_basis")?,
                "settledAt": settled_at.to_string(),
            });
            // The upstream figure is platform-internal: it joins the canonical
            // bytes only under the deployment's opt-in, so the redacted digest
            // and the opted-in digest honestly differ.
            if collector.include_upstream_cost {
                artifact["upstreamCostMinor"] =
                    serde_json::json!(row.try_get::<Option<i64>, _>("upstream_cost_minor")?);
            }
            let canonical = canonicalize(&artifact)?;
            collector.add(
                "usageRecord",
                row.try_get::<String, _>("request_id")?,
                artifact,
                canonical,
                vec![entry_id],
            )?;
        }
        Ok(())
    }

    /// Every non-open plan statement the organization carries — for a period
    /// bundle, the documents the span's usage could have billed through.
    pub(super) async fn collect_plan_statements(
        &self,
        collector: &mut Collector,
        organization_id: Uuid,
    ) -> Result<(), WalletError> {
        if collector.bounded {
            let ids: Vec<Uuid> = sqlx::query_scalar(
                "SELECT statement_id FROM oxsum.plan_statements WHERE organization_id=$1 AND state<>'open' ORDER BY created_at,statement_id LIMIT 1001",
            )
            .bind(organization_id)
            .fetch_all(self.pool())
            .await?;
            collector.check_rows(ids.len())?;
            for id in ids {
                let detail = self.bounded_evidence_statement(organization_id, id).await?;
                self.collect_one_statement(collector, &detail).await?;
            }
            return Ok(());
        }
        let mut after = None;
        loop {
            let page = self.plan_statements(organization_id, after, 100).await?;
            if page.statements.is_empty() {
                break;
            }
            after = page.next_cursor;
            for statement in &page.statements {
                let detail = self
                    .plan_statement(organization_id, statement.statement_id)
                    .await?
                    .ok_or_else(|| invalid("a plan statement vanished mid-collect"))?;
                self.collect_one_statement(collector, &detail).await?;
            }
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// One statement plus its journal — the artifact's committed unit.
    pub(super) async fn collect_one_statement(
        &self,
        collector: &mut Collector,
        detail: &crate::PlanStatementDetail,
    ) -> Result<(), WalletError> {
        // Header, itemization and immutable effects share one database snapshot.
        // Later financial changes cannot mix into this captured statement.
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        if collector.bounded {
            application_publication::check_statement(
                &mut tx,
                collector.organization_id,
                detail.statement.statement_id,
            )
            .await?;
        }
        let detail = crate::plan_statements::statement_snapshot_in(
            &mut tx,
            collector.organization_id,
            detail.statement.statement_id,
        )
        .await?
        .ok_or_else(|| invalid("statement disappeared during evidence collection"))?;
        let journal = match detail.statement.journal_id {
            Some(journal_id) => {
                crate::journals::journal_snapshot_in(&mut tx, collector.organization_id, journal_id)
                    .await?
            }
            None => None,
        };
        let mut accounting = None;
        let mut entry_ids = Vec::new();
        let correction = if let Some(journal) = &journal {
            corrections::capture_in(
                &mut tx,
                journal.journal.journal_id,
                collector.bounded,
                &mut entry_ids,
            )
            .await?
        } else {
            None
        };
        if let Some(journal) = &journal
            && journal.journal.accounting_policy_version == 2
        {
            let period: serde_json::Value = sqlx::query_scalar(
                "SELECT to_jsonb(a) FROM oxsum.plan_accounting_periods a JOIN oxsum.plan_recognition_generations g USING(plan_period_id) WHERE g.journal_id=$1",
            )
            .bind(journal.journal.journal_id)
            .fetch_one(tx.connection())
            .await?;
            let effects:Vec<serde_json::Value>=sqlx::query_scalar("SELECT to_jsonb(e) FROM oxsum.plan_accounting_effects e JOIN oxsum.plan_recognition_generations a ON e.plan_period_id=a.plan_period_id AND e.journal_id IS NOT DISTINCT FROM a.effect_journal_id WHERE a.journal_id=$1 ORDER BY e.created_at,e.effect_id").bind(journal.journal.journal_id).fetch_all(tx.connection()).await?;
            for effect in &effects {
                if let Some(entry) = effect["entry_id"].as_str() {
                    entry_ids.push(Uuid::parse_str(entry).map_err(|e| invalid(&e.to_string()))?);
                }
            }
            let captured_at: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
                .fetch_one(tx.connection())
                .await?;
            let captured_at = captured_at
                .format(&time::format_description::well_known::Rfc3339)
                .map_err(|e| invalid(&e.to_string()))?;
            accounting = Some(
                serde_json::json!({"policyVersion":2,"period":period,"effects":effects,"capturedAt":captured_at,"scope":"Only these committed accounting effects and referenced ledger entries are included. Future recognition and later adjustments are excluded. Actual service delivery and accounting policy compliance remain operator claims."}),
            );
        }
        let source_voids: Vec<serde_json::Value> = sqlx::query_scalar("SELECT to_jsonb(v) FROM oxsum.statement_source_voids v WHERE statement_id=$1 ORDER BY original_line_id")
            .bind(detail.statement.statement_id).fetch_all(tx.connection()).await?;
        for source in &source_voids {
            let id = source["entry_id"]
                .as_str()
                .ok_or_else(|| invalid("source void entry missing"))?;
            entry_ids.push(Uuid::parse_str(id).map_err(|e| invalid(&e.to_string()))?);
        }
        tx.commit().await?;
        let mut artifact = serde_json::json!({
            "v": 1,
            "statement": serde_json::to_value(&detail.statement)
                .map_err(|e| invalid(&e.to_string()))?,
            "lines": serde_json::to_value(&detail.lines)
                .map_err(|e| invalid(&e.to_string()))?,
            "journal": journal
                .as_ref()
                .map(|d| serde_json::to_value(&d.journal))
                .transpose()
                .map_err(|e| invalid(&e.to_string()))?,
            "journalLines": journal
                .as_ref()
                .map(|d| serde_json::to_value(&d.lines))
                .transpose()
                .map_err(|e| invalid(&e.to_string()))?,
        });
        if let Some(accounting) = accounting {
            artifact["accounting"] = accounting;
        }
        if let Some(correction) = correction {
            artifact["correction"] = correction;
        }
        if !source_voids.is_empty() {
            artifact["sourceVoids"] = serde_json::json!(source_voids);
        }
        collector.add(
            "planStatement",
            detail.statement.statement_id.to_string(),
            artifact.clone(),
            canonicalize(&artifact)?,
            entry_ids,
        )?;
        Ok(())
    }

    /// For a statement bundle: the orders, refunds, disputes and credit notes
    /// the statement's lines and journal name — the adjustments a single
    /// statement's evidence must carry.
    pub(super) async fn collect_statement_relations(
        &self,
        collector: &mut Collector,
        detail: &crate::PlanStatementDetail,
    ) -> Result<(), WalletError> {
        let mut order_ids: Vec<Uuid> = Vec::new();
        if let Some(order_id) = detail.statement.paid_order_id {
            order_ids.push(order_id);
        }
        if let Some(journal_id) = detail.statement.journal_id {
            let order:Option<Uuid>=sqlx::query_scalar("SELECT paid_order_id FROM oxsum.invoice_journals WHERE organization_id=$1 AND journal_id=$2 AND state<>'draft'").bind(collector.organization_id).bind(journal_id).fetch_optional(self.pool()).await?.flatten();
            if let Some(order) = order {
                order_ids.push(order);
            }
        }
        order_ids.sort_unstable();
        order_ids.dedup();
        for order_id in order_ids {
            self.collect_one_order(collector, order_id).await?;
        }
        Ok(())
    }

    /// Every payment order, refund, dispute and credit note the organization
    /// carries — a period bundle's complete adjustment set.
    pub(super) async fn collect_orders_and_adjustments(
        &self,
        collector: &mut Collector,
        organization_id: Uuid,
        from: time::Date,
        to: time::Date,
    ) -> Result<(), WalletError> {
        let order_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT order_id FROM oxsum.payment_orders \
             WHERE organization_id = $1 ORDER BY created_at, order_id LIMIT $2",
        )
        .bind(organization_id)
        .bind(collector.row_limit())
        .fetch_all(self.pool())
        .await?;
        collector.check_rows(order_ids.len())?;
        for order_id in order_ids {
            self.collect_one_order(collector, order_id).await?;
        }
        // Orderless adjustments: disputes join through their order, so the
        // orderless set is the org-scoped credit notes that name no order.
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        if collector.bounded {
            let sizes:Vec<i64>=sqlx::query_scalar("SELECT octet_length(to_jsonb(r)::text)::bigint FROM oxsum.credit_notes r WHERE organization_id=$1 ORDER BY created_at,credit_note_id LIMIT 1001").bind(organization_id).fetch_all(tx.connection()).await?;
            application_publication::check_sizes(&sizes)?;
        }
        let notes: Vec<sqlx::postgres::PgRow> = sqlx::query(
            "SELECT credit_note_id, organization_id, order_id, refund_id, entry_id, \
                    amount_minor, reason, state, created_at \
             FROM oxsum.credit_notes \
             WHERE organization_id = $1 ORDER BY created_at, credit_note_id LIMIT $2",
        )
        .bind(organization_id)
        .bind(collector.row_limit())
        .fetch_all(tx.connection())
        .await?;
        tx.commit().await?;
        collector.check_rows(notes.len())?;
        for row in &notes {
            self.collect_credit_note_row(collector, row)?;
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        if collector.bounded {
            let sizes: Vec<i64> = sqlx::query_scalar("SELECT octet_length(to_jsonb(r)::text)::bigint FROM oxsum.request_corrections r WHERE organization_id=$1 AND booked_on BETWEEN $2 AND $3 ORDER BY created_at,correction_id LIMIT 1001").bind(organization_id).bind(from).bind(to).fetch_all(tx.connection()).await?;
            application_publication::check_sizes(&sizes)?;
        }
        let rows = sqlx::query("SELECT * FROM oxsum.request_corrections WHERE organization_id=$1 AND booked_on BETWEEN $2 AND $3 ORDER BY created_at,correction_id LIMIT $4")
            .bind(organization_id).bind(from).bind(to).bind(collector.row_limit()).fetch_all(tx.connection()).await?;
        tx.commit().await?;
        collector.check_rows(rows.len())?;
        for row in rows {
            let id: Uuid = row.try_get("correction_id")?;
            let source: Uuid = row.try_get("source_entry_id")?;
            let entry: Uuid = row.try_get("entry_id")?;
            let artifact = serde_json::json!({"v":1,"row":{"correctionId":id,"organizationId":organization_id,"sourceEntryId":source,"sourceHash":row.try_get::<String,_>("source_hash")?,"entryId":entry,"contentHash":row.try_get::<String,_>("content_hash")?,"amountMinor":row.try_get::<i64,_>("amount_minor")?,"bookedOn":row.try_get::<time::Date,_>("booked_on")?.to_string(),"reason":row.try_get::<String,_>("reason")?,"actorId":row.try_get::<Uuid,_>("actor_id")?,"createdAt":row.try_get::<OffsetDateTime,_>("created_at")?.to_string()},"entryIds":[source.to_string(),entry.to_string()]});
            collector.add(
                "requestCorrection",
                id.to_string(),
                artifact.clone(),
                canonicalize(&artifact)?,
                vec![source, entry],
            )?;
        }
        Ok(())
    }

    /// One order plus its fulfillment, refunds, disputes and credit notes —
    /// the money trail a payment left.
    async fn collect_one_order(
        &self,
        collector: &mut Collector,
        order_id: Uuid,
    ) -> Result<(), WalletError> {
        let (order, fulfillment, refunds) = if collector.bounded {
            let Some(parts) = self
                .bounded_evidence_order(collector.organization_id, order_id)
                .await?
            else {
                return Ok(());
            };
            parts
        } else {
            let Some(order) = self
                .payment_order(collector.organization_id, order_id)
                .await?
            else {
                return Ok(());
            };
            (
                order,
                self.payment_fulfillment(order_id).await?,
                self.order_refunds(collector.organization_id, order_id)
                    .await?,
            )
        };
        let artifact = serde_json::json!({
            "v": 1,
            "order": serde_json::to_value(&order).map_err(|e| invalid(&e.to_string()))?,
            "fulfillment": fulfillment
                .map(|f| serde_json::to_value(&f))
                .transpose()
                .map_err(|e| invalid(&e.to_string()))?,
        });
        collector.add(
            "paymentOrder",
            order_id.to_string(),
            artifact.clone(),
            canonicalize(&artifact)?,
            Vec::new(),
        )?;

        for refund in &refunds {
            self.collect_refund(collector, refund).await?;
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        if collector.bounded {
            let sizes:Vec<i64>=sqlx::query_scalar("SELECT octet_length(to_jsonb(r)::text)::bigint FROM oxsum.disputes r WHERE order_id=$1 AND organization_id=$2 ORDER BY created_at,dispute_id LIMIT 1001").bind(order_id).bind(collector.organization_id).fetch_all(tx.connection()).await?;
            application_publication::check_sizes(&sizes)?;
        }
        let disputes: Vec<sqlx::postgres::PgRow> = sqlx::query(
            "SELECT dispute_id, order_id, organization_id, provider_dispute_id, \
                    amount_minor, currency, state, recharge_entry_id, created_at, updated_at \
             FROM oxsum.disputes \
             WHERE order_id = $1 AND organization_id = $2 ORDER BY created_at, dispute_id LIMIT $3",
        )
        .bind(order_id)
        .bind(collector.organization_id)
        .bind(collector.row_limit())
        .fetch_all(tx.connection())
        .await?;
        tx.commit().await?;
        collector.check_rows(disputes.len())?;
        for row in &disputes {
            self.collect_dispute_row(collector, row)?;
        }
        Ok(())
    }

    /// One refund — plus the credit note its approval issued, when it has one.
    async fn collect_refund(
        &self,
        collector: &mut Collector,
        refund: &crate::OrderRefund,
    ) -> Result<(), WalletError> {
        let mut entry_ids = Vec::new();
        if let Some(note_id) = refund.note_id
            && let Some(entry_id) = self.credit_note_entry(note_id).await?
        {
            entry_ids.push(entry_id);
        }
        let artifact = serde_json::json!({
            "v": 1,
            "row": serde_json::to_value(refund).map_err(|e| invalid(&e.to_string()))?,
            "entryIds": entry_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        });
        collector.add(
            "refund",
            refund.refund_id.to_string(),
            artifact.clone(),
            canonicalize(&artifact)?,
            entry_ids,
        )?;
        Ok(())
    }

    /// The credit note's ledger entry — the link a refund's `applied` state
    /// carries when its note landed.
    async fn credit_note_entry(&self, note_id: Uuid) -> Result<Option<Uuid>, WalletError> {
        sqlx::query_scalar("SELECT entry_id FROM oxsum.credit_notes WHERE credit_note_id = $1")
            .bind(note_id)
            .fetch_optional(self.pool())
            .await
            .map(|row| row.flatten())
            .map_err(WalletError::from)
    }

    /// One dispute row — a `lost` one's `recharge_entry_id` is the ledger link.
    fn collect_dispute_row(
        &self,
        collector: &mut Collector,
        row: &sqlx::postgres::PgRow,
    ) -> Result<(), WalletError> {
        let dispute_id: Uuid = row.try_get("dispute_id")?;
        let recharge: Option<Uuid> = row.try_get("recharge_entry_id")?;
        let artifact = serde_json::json!({
            "v": 1,
            "row": {
                "disputeId": dispute_id,
                "orderId": row.try_get::<Uuid, _>("order_id")?,
                "organizationId": row.try_get::<Uuid, _>("organization_id")?,
                "providerDisputeId": row.try_get::<String, _>("provider_dispute_id")?,
                "amountMinor": row.try_get::<i64, _>("amount_minor")?,
                "currency": row.try_get::<String, _>("currency")?,
                "state": row.try_get::<String, _>("state")?,
                "rechargeEntryId": recharge,
                "createdAt": row.try_get::<OffsetDateTime, _>("created_at")?.to_string(),
                "updatedAt": row.try_get::<OffsetDateTime, _>("updated_at")?.to_string(),
            },
            "entryIds": recharge.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        });
        collector.add(
            "dispute",
            dispute_id.to_string(),
            artifact.clone(),
            canonicalize(&artifact)?,
            recharge.into_iter().collect(),
        )?;
        Ok(())
    }

    /// One credit note row — its `entry_id` is the ledger entry that carries
    /// the credit, the artifact's own proof link.
    fn collect_credit_note_row(
        &self,
        collector: &mut Collector,
        row: &sqlx::postgres::PgRow,
    ) -> Result<(), WalletError> {
        let note_id: Uuid = row.try_get("credit_note_id")?;
        let entry_id: Option<Uuid> = row.try_get("entry_id")?;
        let artifact = serde_json::json!({
            "v": 1,
            "row": {
                "creditNoteId": note_id,
                "organizationId": row.try_get::<Uuid, _>("organization_id")?,
                "orderId": row.try_get::<Option<Uuid>, _>("order_id")?,
                "refundId": row.try_get::<Option<Uuid>, _>("refund_id")?,
                "entryId": entry_id,
                "amountMinor": row.try_get::<i64, _>("amount_minor")?,
                "reason": row.try_get::<String, _>("reason")?,
                "state": row.try_get::<String, _>("state")?,
                "createdAt": row.try_get::<OffsetDateTime, _>("created_at")?.to_string(),
            },
            "entryIds": entry_id.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        });
        collector.add(
            "creditNote",
            note_id.to_string(),
            artifact.clone(),
            canonicalize(&artifact)?,
            entry_id.into_iter().collect(),
        )?;
        Ok(())
    }

    /// The day seals covering `[from, to]` — the anchored days the span's
    /// usage booked under.
    pub(super) async fn collect_day_seals(
        &self,
        collector: &mut Collector,
        organization_id: Uuid,
        tenant_id: &str,
        from: time::Date,
        to: time::Date,
    ) -> Result<(), WalletError> {
        // The latest anchor on or after the span's end — the one the
        // completeness proof pins the customer's head to.
        let anchor: Option<(Uuid, Vec<u8>)> = sqlx::query_as(
            "SELECT entry_id, map_root FROM oxsum.usage_anchors \
             WHERE organization_id = $1 AND day >= $2 ORDER BY day LIMIT 1",
        )
        .bind(organization_id)
        .bind(to)
        .fetch_optional(self.pool())
        .await?;
        let Some((anchor_entry, map_root)) = anchor else {
            return Ok(());
        };
        let map_root = Hash::from_bytes(map_root.as_slice().try_into().map_err(|_| {
            WalletError::InvalidInput("the anchor's map root is not 32 bytes".into())
        })?);
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        if collector.bounded {
            let sizes:Vec<i64>=sqlx::query_scalar("SELECT octet_length(to_jsonb(r)::text)::bigint FROM oxsum.usage_day_log r WHERE tenant_id=$1 AND day >= $2 AND day <= $3 ORDER BY end_user,day LIMIT 1001").bind(tenant_id).bind(from).bind(to).fetch_all(tx.connection()).await?;
            application_publication::check_sizes(&sizes)?;
        }
        let leaves: Vec<(String, time::Date, Vec<u8>)> = sqlx::query_as(
            "SELECT end_user, day, leaf_hash FROM oxsum.usage_day_log \
             WHERE tenant_id = $1 AND day >= $2 AND day <= $3 ORDER BY end_user, day LIMIT $4",
        )
        .bind(tenant_id)
        .bind(from)
        .bind(to)
        .bind(collector.row_limit())
        .fetch_all(tx.connection())
        .await?;
        tx.commit().await?;
        collector.check_rows(leaves.len())?;
        for (end_user, day, leaf) in leaves {
            let leaf = Hash::from_bytes(leaf.as_slice().try_into().map_err(|_| {
                WalletError::InvalidInput("a stored day leaf is not 32 bytes".into())
            })?);
            let artifact = serde_json::json!({
                "v": 1,
                "day": day.to_string(),
                "endUser": end_user,
                "leafHash": leaf.to_hex(),
                "anchorEntryId": anchor_entry.to_string(),
                "mapRoot": map_root.to_hex(),
            });
            collector.add(
                "daySeal",
                format!("{end_user}/{day}"),
                artifact.clone(),
                canonicalize(&artifact)?,
                vec![anchor_entry],
            )?;
        }
        Ok(())
    }

    /// The day seals a statement's period covered — `periodStart`/`periodEnd`
    /// on the statement name the span.
    pub(super) async fn collect_day_seals_for_statement(
        &self,
        collector: &mut Collector,
        tenant_id: &str,
        detail: &crate::PlanStatementDetail,
    ) -> Result<(), WalletError> {
        let (Some(start), Some(end)) = (detail.statement.period_start, detail.statement.period_end)
        else {
            return Ok(());
        };
        self.collect_day_seals(
            collector,
            collector.organization_id,
            tenant_id,
            start.date(),
            end.date(),
        )
        .await
    }

    /// Appends the marker, freezes the bundle, and writes the descriptor row —
    /// the shared tail of both mints. Returns the descriptor the API lists.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn commit_bundle(
        &self,
        wallet: &Wallet,
        collector: Collector,
        kind: EvidenceKind,
        period_from: Option<time::Date>,
        period_to: Option<time::Date>,
        statement_id: Option<Uuid>,
        key: Option<&crate::HeadSigningKey>,
    ) -> Result<EvidenceBundleRow, WalletError> {
        let bounded = collector.bounded;
        let organization_id = collector.organization_id;
        let scope_key = match kind {
            EvidenceKind::Period => format!(
                "period/{}/{}/{}",
                organization_id,
                period_from.ok_or_else(|| invalid("a period kind names its span"))?,
                period_to.ok_or_else(|| invalid("a period kind names its span"))?
            ),
            EvidenceKind::Statement => format!(
                "statement/{}/{}",
                organization_id,
                statement_id.ok_or_else(|| invalid("a statement kind names its id"))?
            ),
        };
        let bundle_id = *wallet
            .event_id_for(&format!("evidence-bundle/{scope_key}"))
            .as_uuid();
        // Atomic insert chooses one immutable source snapshot. It commits
        // before any marker write; no pooled connection is held across Wallet
        // calls. Concurrent publishers therefore all anchor identical inputs.
        if bounded {
            application_publication::check_collector(&collector)?;
        }
        sqlx::query("INSERT INTO oxsum.evidence_mint_inputs(scope_key,organization_id,collector) VALUES($1,$2,$3) ON CONFLICT(scope_key) DO NOTHING")
            .bind(&scope_key).bind(organization_id).bind(serde_json::to_value(&collector).map_err(|e|invalid(&e.to_string()))?)
            .execute(self.pool()).await?;
        if let Some(existing) = self.evidence_bundle(organization_id, bundle_id).await? {
            return Ok(existing);
        }
        let frozen:Option<serde_json::Value>=sqlx::query_scalar("SELECT CASE WHEN NOT $3 OR octet_length(collector::text)<=4194304 THEN collector END FROM oxsum.evidence_mint_inputs WHERE scope_key=$1 AND organization_id=$2")
            .bind(&scope_key).bind(organization_id).bind(bounded).fetch_one(self.pool()).await?;
        let frozen = frozen.ok_or_else(|| {
            WalletError::Conflict("retained evidence capture exceeds application limits".into())
        })?;
        let collector: Collector =
            serde_json::from_value(frozen).map_err(|e| invalid(&e.to_string()))?;
        if bounded {
            application_publication::check_collector(&collector)?;
            application_publication::check_entries(self, wallet, &collector).await?;
        }
        let include_upstream_cost = collector.include_upstream_cost;
        let (mut manifest_entries, artifacts, mut entry_ids) = collector.finish();
        manifest_entries.sort_by(|a, b| {
            (a.kind.as_str(), a.id.as_str()).cmp(&(b.kind.as_str(), b.id.as_str()))
        });
        let excluded = evidence_scope(include_upstream_cost).excluded;
        let manifest_canonical = serde_json::to_string(&EvidenceManifestV1 {
            v: 1,
            kind: kind.as_str(),
            organization_id: &organization_id.to_string(),
            covered: SCOPE_COVERED,
            excluded: &excluded,
            entries: &manifest_entries,
        })
        .map_err(|e| invalid(&e.to_string()))?;
        let manifest_digest = evidence_manifest_digest(&manifest_canonical);
        let description = serde_json::json!({
            "v": 1,
            "kind": kind.as_str(),
            "organizationId": organization_id,
            "scope": scope_key,
            "manifestDigest": manifest_digest.to_hex(),
            "artifactCount": manifest_entries.len(),
        })
        .to_string();
        let (marker_id, log_index) = wallet
            .anchor_evidence_bundle(&scope_key, &description, manifest_digest)
            .await?;

        // The bundle's entries: the marker first, then every ledger id the
        // artifacts named — deduplicated, each proven against one head.
        entry_ids.sort_unstable();
        entry_ids.dedup();
        let ids: Vec<(EntryId, String, String)> = entry_ids
            .iter()
            .map(|(uuid, (kind, id))| (EntryId::from_uuid(*uuid), kind.clone(), id.clone()))
            .collect();
        let (head, marker, mut entries) = wallet.evidence_entry_bundles(marker_id, &ids).await?;
        entries.insert(0, marker);
        let signed = match key {
            Some(key) => Some(wallet.signed_head_at(key, head.size).await?),
            None => None,
        };
        let (note, key_name, public_key, key_hash) = match signed {
            Some(signed) => (
                Some(signed.note),
                Some(signed.key.name),
                Some(hex_bytes(&signed.key.public_key)),
                Some(hex_bytes(&signed.key.key_hash)),
            ),
            None => (None, None, None, None),
        };

        let bundle = EvidenceBundle {
            version: 2,
            kind: kind.as_str().to_owned(),
            bundle_id: marker_id.as_uuid().to_string(),
            organization_id: organization_id.to_string(),
            manifest_digest: manifest_digest.to_hex(),
            period_from: period_from.map(|d| d.to_string()),
            period_to: period_to.map(|d| d.to_string()),
            statement_id: statement_id.map(|id| id.to_string()),
            anchor_log_index: log_index as i64,
            scope: evidence_scope(include_upstream_cost),
            artifacts,
            manifest: manifest_entries,
            entries,
            head,
            note,
            key_name,
            public_key,
            key_hash,
        };
        let bundle_json = serde_json::to_vec(&bundle).map_err(|e| invalid(&e.to_string()))?;
        if bounded && bundle_json.len() > 16 * 1024 * 1024 {
            return Err(WalletError::Conflict(
                "evidence exceeds the 16 MiB publication bound".into(),
            ));
        }
        let entry_count = bundle.entries.len() as i64;

        // A concurrent publisher can conflict on either the primary key or
        // a partial scope index. Cover all arbiters, then read only our exact
        // deterministic marker identity; never adopt a different scope's row.
        sqlx::query(
            "INSERT INTO oxsum.evidence_bundles \
             (bundle_id, organization_id, kind, period_from, period_to, statement_id, \
              manifest_digest, anchor_log_index, bundle_json, entry_count) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT DO NOTHING",
        )
        .bind(*marker_id.as_uuid())
        .bind(organization_id)
        .bind(kind.as_str())
        .bind(period_from)
        .bind(period_to)
        .bind(statement_id)
        .bind(manifest_digest.to_hex())
        .bind(log_index as i64)
        .bind(&bundle_json)
        .bind(entry_count)
        .execute(self.pool())
        .await?;

        self.evidence_bundle(organization_id, bundle_id)
            .await?
            .ok_or_else(|| invalid("published evidence descriptor missing"))
    }

    /// The standing period bundle for `(organization, from, to)` — the replay
    /// path a second mint takes.
    async fn evidence_bundle_by_period(
        &self,
        organization_id: Uuid,
        from: time::Date,
        to: time::Date,
    ) -> Result<Option<EvidenceBundleRow>, WalletError> {
        let row = sqlx::query(
            "SELECT bundle_id, manifest_digest, anchor_log_index, entry_count, created_at \
             FROM oxsum.evidence_bundles \
             WHERE organization_id = $1 AND kind = 'period' \
               AND period_from = $2 AND period_to = $3",
        )
        .bind(organization_id)
        .bind(from)
        .bind(to)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok(EvidenceBundleRow {
                bundle_id: row.try_get("bundle_id")?,
                organization_id,
                kind: EvidenceKind::Period,
                period_from: Some(from),
                period_to: Some(to),
                statement_id: None,
                manifest_digest: row.try_get("manifest_digest")?,
                anchor_log_index: row.try_get("anchor_log_index")?,
                entry_count: row.try_get("entry_count")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .transpose()
    }

    /// The standing statement bundle — a statement's evidence mints once.
    async fn evidence_bundle_by_statement(
        &self,
        organization_id: Uuid,
        statement_id: Uuid,
    ) -> Result<Option<EvidenceBundleRow>, WalletError> {
        let row = sqlx::query(
            "SELECT bundle_id, manifest_digest, anchor_log_index, entry_count, created_at \
             FROM oxsum.evidence_bundles \
             WHERE organization_id = $1 AND kind = 'statement' AND statement_id = $2",
        )
        .bind(organization_id)
        .bind(statement_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok(EvidenceBundleRow {
                bundle_id: row.try_get("bundle_id")?,
                organization_id,
                kind: EvidenceKind::Statement,
                period_from: None,
                period_to: None,
                statement_id: Some(statement_id),
                manifest_digest: row.try_get("manifest_digest")?,
                anchor_log_index: row.try_get("anchor_log_index")?,
                entry_count: row.try_get("entry_count")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .transpose()
    }

    /// A bundle's descriptor by id — `None` when the id is no bundle or not
    /// the organization's.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn evidence_bundle(
        &self,
        organization_id: Uuid,
        bundle_id: Uuid,
    ) -> Result<Option<EvidenceBundleRow>, WalletError> {
        let row = sqlx::query(
            "SELECT kind, period_from, period_to, statement_id, manifest_digest, \
                    anchor_log_index, entry_count, created_at \
             FROM oxsum.evidence_bundles \
             WHERE bundle_id = $1 AND organization_id = $2",
        )
        .bind(bundle_id)
        .bind(organization_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            let kind = EvidenceKind::parse(&row.try_get::<String, _>("kind")?)
                .ok_or_else(|| WalletError::Misconfigured("unknown bundle kind".into()))?;
            Ok(EvidenceBundleRow {
                bundle_id,
                organization_id,
                kind,
                period_from: row.try_get("period_from")?,
                period_to: row.try_get("period_to")?,
                statement_id: row.try_get("statement_id")?,
                manifest_digest: row.try_get("manifest_digest")?,
                anchor_log_index: row.try_get("anchor_log_index")?,
                entry_count: row.try_get("entry_count")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .transpose()
    }

    /// The frozen bundle bytes — what the owner download and the share link
    /// both serve verbatim.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn evidence_bundle_json(
        &self,
        bundle_id: Uuid,
    ) -> Result<Option<Vec<u8>>, WalletError> {
        sqlx::query_scalar("SELECT bundle_json FROM oxsum.evidence_bundles WHERE bundle_id = $1")
            .bind(bundle_id)
            .fetch_optional(self.pool())
            .await
            .map_err(WalletError::from)
    }

    /// The organization's minted bundles, newest first — descriptors only.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn evidence_bundles_of(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<EvidenceBundleRow>, WalletError> {
        let rows = sqlx::query(
            "SELECT bundle_id, kind, period_from, period_to, statement_id, \
                    manifest_digest, anchor_log_index, entry_count, created_at \
             FROM oxsum.evidence_bundles WHERE organization_id = $1 \
             ORDER BY created_at DESC",
        )
        .bind(organization_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                let kind = EvidenceKind::parse(&row.try_get::<String, _>("kind")?)
                    .ok_or_else(|| WalletError::Misconfigured("unknown bundle kind".into()))?;
                Ok(EvidenceBundleRow {
                    bundle_id: row.try_get("bundle_id")?,
                    organization_id,
                    kind,
                    period_from: row.try_get("period_from")?,
                    period_to: row.try_get("period_to")?,
                    statement_id: row.try_get("statement_id")?,
                    manifest_digest: row.try_get("manifest_digest")?,
                    anchor_log_index: row.try_get("anchor_log_index")?,
                    entry_count: row.try_get("entry_count")?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect()
    }
}
