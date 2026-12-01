//! Atomic period boundary, actual Cala checkpoint and evidence-only seal marker.

use oxsum_verify::accounting::{BalanceCheckpoint, EventKind, PeriodSeal, UsageDayCheckpoint};
use time::{Date, OffsetDateTime};

use super::customer_store::CustomerStore;
use super::{Accounting, FinancialOp, Intent, chart, runtime};
use crate::{WalletError, financial_evidence};

type UsageDayRow = (Date, String, i64, Vec<u8>, Vec<u8>);

impl CustomerStore {
    pub(crate) async fn seals(&self) -> Result<Vec<PeriodSeal>, WalletError> {
        let rows:Vec<Vec<u8>>=sqlx::query_scalar("SELECT checkpoint FROM oxsum.financial_period_seals WHERE business_id=$1 AND customer_id=$2 ORDER BY starts_on")
            .bind(self.scope.business).bind(self.scope.customer).fetch_all(self.pool()).await?;
        rows.into_iter()
            .map(|bytes| {
                let seal: PeriodSeal = serde_json::from_slice(&bytes).map_err(runtime::fault)?;
                seal.verify().map_err(runtime::fault)?;
                Ok(seal)
            })
            .collect()
    }
    pub(crate) async fn close_month(&self, first: Date) -> Result<PeriodSeal, WalletError> {
        let last = first
            .replace_day(first.month().length(first.year()))
            .map_err(runtime::fault)?;
        if first.day() != 1 || last >= OffsetDateTime::now_utc().date() {
            return Err(crate::error::invalid(
                "only a completed UTC month can be closed",
            ));
        }
        let mut op = FinancialOp::for_customer(self.pool(), self.scope.customer).await?;
        op.lock_customer(self.scope).await?;
        let existing:Option<Vec<u8>>=sqlx::query_scalar("SELECT checkpoint FROM oxsum.financial_period_seals WHERE business_id=$1 AND customer_id=$2 AND starts_on=$3")
            .bind(self.scope.business).bind(self.scope.customer).bind(first).fetch_optional(op.connection()).await?;
        if let Some(bytes) = existing {
            let seal: PeriodSeal = serde_json::from_slice(&bytes).map_err(runtime::fault)?;
            seal.verify().map_err(runtime::fault)?;
            return Ok(seal);
        }
        let previous:Option<Vec<u8>>=sqlx::query_scalar("SELECT checkpoint FROM oxsum.financial_period_seals WHERE business_id=$1 AND customer_id=$2 ORDER BY starts_on DESC LIMIT 1")
            .bind(self.scope.business).bind(self.scope.customer).fetch_optional(op.connection()).await?;
        let previous: Option<PeriodSeal> = previous
            .map(|bytes| serde_json::from_slice(&bytes).map_err(runtime::fault))
            .transpose()?;
        if let Some(previous) = &previous {
            previous.verify().map_err(runtime::fault)?;
            if previous.ends_on >= first.to_julian_day() - 2_440_588 {
                return Err(crate::error::invalid("period overlaps an existing seal"));
            }
        }
        // A pre-close request may still add usage to this period. Refuse until
        // its durable closure has committed under the same customer guard.
        let open: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.request_operations WHERE organization_id=$1 AND created_at < $2 AND state IN ('created','leased','running'))")
            .bind(self.scope.customer).bind(last.next_day().ok_or_else(|| runtime::fault("period end overflow"))?.midnight().assume_utc())
            .fetch_one(op.connection()).await?;
        if open {
            return Err(WalletError::Conflict(
                "open operations still own the period".into(),
            ));
        }
        let rows: Vec<UsageDayRow> = sqlx::query_as("SELECT day,end_user,entry_count,rows_root,leaf_hash FROM oxsum.usage_day_log WHERE tenant_id=(SELECT tenant_id FROM oxsum.organizations WHERE organization_id=$1) AND day BETWEEN $2 AND $3 ORDER BY day,end_user COLLATE \"C\"")
            .bind(self.scope.customer).bind(first).bind(last).fetch_all(op.connection()).await?;
        let mut usage_days = Vec::with_capacity(rows.len());
        for (day, end_user, count, root, leaf) in rows {
            let hash = |bytes: Vec<u8>| -> Result<doubleentry::Hash, WalletError> {
                Ok(doubleentry::Hash::from_bytes(
                    bytes
                        .try_into()
                        .map_err(|_| runtime::fault("usage-day hash length"))?,
                ))
            };
            usage_days.push(
                UsageDayCheckpoint::try_new(
                    day.to_julian_day() - 2_440_588,
                    end_user,
                    u64::try_from(count).map_err(runtime::fault)?,
                    hash(root)?,
                    hash(leaf)?,
                )
                .map_err(runtime::fault)?,
            );
        }
        let head = financial_evidence::head_in(&mut op, self.scope).await?;
        let mut checkpoint = Vec::new();
        for definition in &chart::CHART {
            let balance = self
                .accounting
                .balance_in(op.connection(), self.scope, definition.purpose)
                .await?;
            checkpoint.push(BalanceCheckpoint::new(
                Accounting::account(self.scope, definition.purpose),
                definition.purpose,
                balance.settled,
                balance.reserved,
            ));
        }
        let (first_index,last_index,count):(Option<i64>,Option<i64>,i64)=sqlx::query_as("SELECT min(position),max(position),count(*) FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND (record_json->>'bookingDay')::integer BETWEEN $3 AND $4")
            .bind(self.scope.business).bind(self.scope.customer).bind(first.to_julian_day()-2_440_588).bind(last.to_julian_day()-2_440_588).fetch_one(op.connection()).await?;
        let consistency = match &previous {
            Some(p) if p.tree_head.size > 0 => Some(
                financial_evidence::consistency_on(
                    op.connection(),
                    self.scope,
                    p.tree_head.size,
                    head.size,
                )
                .await?,
            ),
            _ => None,
        };
        let origin = format!(
            "oxsum/accounting/{}/{}/{}/{}",
            self.scope.deployment, self.scope.business, self.scope.customer, self.scope.generation
        );
        let seal = PeriodSeal::try_new(
            origin,
            format!("{:04}-{:02}", first.year(), u8::from(first.month())),
            first.to_julian_day() - 2_440_588,
            last.to_julian_day() - 2_440_588,
            first_index
                .map(|n| u64::try_from(n).map_err(runtime::fault))
                .transpose()?,
            last_index
                .map(|n| u64::try_from(n).map_err(runtime::fault))
                .transpose()?,
            u64::try_from(count).map_err(runtime::fault)?,
            head,
            checkpoint,
            usage_days,
            previous.as_ref().map(|p| p.seal_hash),
            consistency,
        )
        .map_err(runtime::fault)?;
        let key = format!("period-seal/{}", seal.period);
        let intent = Intent::new(
            doubleentry::EntryId::from_uuid(self.scope.event_id(&key)),
            doubleentry::IdempotencyKey::new(key.as_bytes().to_vec()).map_err(runtime::fault)?,
            OffsetDateTime::now_utc().date(),
        )
        .marker(EventKind::PeriodSeal)
        .with_description(
            doubleentry::Description::new(seal.marker_description().map_err(runtime::fault)?)
                .map_err(runtime::fault)?,
        )
        .with_document(
            doubleentry::DocumentRef::new("oxsum/accounting-period-seal/v1", seal.seal_hash)
                .map_err(runtime::fault)?,
        );
        let marker = self
            .accounting
            .post_intent_in(&mut op, self.scope, intent)
            .await?;
        sqlx::query("INSERT INTO oxsum.financial_period_seals (business_id,customer_id,stream_id,starts_on,ends_on,prefix_size,prefix_root,checkpoint,event_id) SELECT $1,$2,stream_id,$3,$4,$5,$6,$7,$8 FROM oxsum.financial_evidence_streams WHERE business_id=$1 AND customer_id=$2 AND generation=$9")
            .bind(self.scope.business).bind(self.scope.customer).bind(first).bind(last).bind(head.size as i64).bind(head.root.as_bytes().as_slice())
            .bind(serde_json::to_vec(&seal).map_err(runtime::fault)?).bind(marker.record.context.event_id).bind(self.scope.generation).execute(op.connection()).await?;
        op.commit().await?;
        Ok(seal)
    }
}
